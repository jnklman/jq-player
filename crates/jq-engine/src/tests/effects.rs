//! Effects on voices and busses: what goes through them, their tails, and changes while they sound. What each of them does
//! by itself is tested in `fx`.

use super::*;

pub(super) fn effect(id: u64, settings: EffectSettings) -> EffectParams {
    EffectParams { id: EffectId(id), on: true, settings }
}

/// Echoes after `time` seconds, each half as loud, with the signal itself.
pub(super) fn echo(time: f32) -> EffectSettings {
    EffectKind::Delay { time, feedback: 0.5, high_cut: 20_000.0, ping_pong: false }.mixed(1.0, 1.0)
}

pub(super) fn bell(freq: f32, gain_db: f32) -> EffectSettings {
    let mut bands = [None; MAX_BANDS];
    bands[0] = Some(Band { shape: BandShape::Bell, freq, gain_db, q: 1.0 });
    EffectKind::Eq(bands).into()
}

pub(super) fn reverb(decay: f32) -> EffectSettings {
    room([decay, 0.01, 0.5, 0.4]).mixed(1.0, 1.0)
}

/// A reverb of that decay, pre-delay, size and damping.
pub(super) fn room([decay, pre_delay, size, damping]: [f32; 4]) -> EffectKind {
    EffectKind::Reverb { decay, pre_delay, size, damping, low_cut: 20.0, high_cut: 20_000.0 }
}

pub(super) fn limiter(ceiling_db: f32) -> EffectSettings {
    EffectKind::Limiter { ceiling_db, release: 0.05 }.into()
}

pub(super) fn compressor(threshold_db: f32) -> EffectSettings {
    EffectKind::Compressor {
        threshold_db,
        ratio: 4.0,
        knee_db: 6.0,
        attack: 0.005,
        release: 0.05,
        gain_db: 6.0,
        detector: DetectorSettings::WHOLE,
    }
    .into()
}

/// A compressor that goes by something else than its signal.
pub(super) fn keyed(threshold_db: f32, key: Key) -> EffectSettings {
    let mut settings = compressor(threshold_db);
    if let EffectKind::Compressor { detector, .. } = &mut settings.kind {
        detector.key = key;
    }
    settings
}

pub(super) fn lofi([drive, noise, crackle]: [f32; 3]) -> EffectSettings {
    grit([drive, noise, crackle], FULL_BIT_DEPTH, FULL_SAMPLE_RATE)
}

/// A Lo-Fi of so many bits and samples a second.
pub(super) fn grit([drive, noise, crackle]: [f32; 3], bit_depth: f32, sample_rate: f32) -> EffectSettings {
    EffectKind::Lofi { drive, bit_depth, sample_rate, noise, crackle }.into()
}

/// [`gate`] as an expander of 1 to `ratio`.
pub(super) fn expander(ratio: u32, threshold_db: f32, range_db: f32, key: Key) -> EffectSettings {
    let mut by = gate(threshold_db, range_db, key);
    if let EffectKind::Gate { mode, .. } = &mut by.kind {
        *mode = GateMode::Expander(ratio);
    }
    by
}

/// A gate that lowers by `range_db` within 50 ms.
pub(super) fn gate(threshold_db: f32, range_db: f32, key: Key) -> EffectSettings {
    let detector = DetectorSettings { key, ..DetectorSettings::WHOLE };
    let (attack, hold, release) = (0.002, 0.02, 0.05);
    EffectKind::Gate { mode: GateMode::Gate, threshold_db, range_db, attack, hold, release, detector }.into()
}

/// Of the width `width`, with what `choose` changes of the sides.
pub(super) fn stereo(width: f32, choose: impl FnOnce(&mut StereoChoices)) -> EffectSettings {
    let mut choices = StereoChoices::default();
    choose(&mut choices);
    EffectKind::Stereo { width, choices }.into()
}

/// Effects that are there but change nothing.
fn idle() -> Vec<EffectParams> {
    vec![
        effect(1, bell(300.0, 0.0)),
        effect(3, lofi([0.0; 3])),
        effect(4, gate(-6.0, 0.0, Key::Own)),
        effect(5, gate(-6.0, -80.0, Key::Nothing)),
        effect(6, stereo(1.0, |_| {})),
        EffectParams { on: false, ..effect(2, reverb(2.0)) },
    ]
}

/// A voice of `value` for `frames` frames, with these effects.
pub(super) fn with_effects(frames: usize, value: f32, effects: &[EffectParams]) -> VoiceParams {
    let mut p = VoiceParams::new(constant_buffer(frames, value));
    p.effects = effects.to_vec();
    p
}

/// `S` for `Started`, `N` for `NearEnd`, `E` for `SourceEnded`, `F` for `Finished` among the pending events.
fn ends(ctl: &mut Controller) -> String {
    let letter = |e| match e {
        Event::Started(_) => Some('S'),
        Event::NearEnd(_) => Some('N'),
        Event::SourceEnded(_) => Some('E'),
        Event::Finished { .. } => Some('F'),
        Event::Rejected { .. } => Some('R'),
        _ => None,
    };
    ctl.poll_events().filter_map(letter).collect()
}

/// Renders until every voice is gone; gives what was heard on the left and the frames that took, in callbacks of 10.
fn ring_out(mix: &mut Mixer) -> Vec<f32> {
    let mut heard = Vec::new();
    while mix.active_voices() > 0 && heard.len() < 100_000 {
        heard.extend(left(mix, 10));
    }
    heard
}

pub(super) struct Dice(pub(super) u32);

impl Dice {
    pub(super) fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % sides
    }
}

/// Whatever is done to a voice, with effects that change nothing it is the same to the bit as without: pauses, stops
/// and exits in the middle of a block, fades, jumps, rates, a stretcher.
#[test]
fn idle_effects_change_nothing_whatever_is_done() {
    for seed in 1..400 {
        let mut dice = Dice(seed * 7919);
        let samples = (0..6000).map(|_| dice.roll(1000) as f32 / 1000.0 - 0.5).collect();
        let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
        p.loops = [vamp(400, 700), LoopRegion { repeats: Some(2), ..vamp(1500, 1600) }].into();
        p.marks = [450, 500, 640].into();
        (p.loop_crossfade_frames, p.end_blend_frames) = (dice.roll(3) * 20, dice.roll(2) * 100);
        (p.fade_in_frames, p.end_fade_frames) = (dice.roll(2) * 200, dice.roll(2) * 300);
        p.notify_before_end = Some(200);
        if seed % 3 == 1 {
            (p.rate, p.pitch) = (1.3, 1.3);
        }
        if seed % 5 == 1 {
            p.pitch = 0.8;
        }
        let run = |effects: Vec<EffectParams>| {
            let mut dice = Dice(seed);
            let (mut ctl, mut mix) = setup_hz(2);
            let id = ctl.play(VoiceParams { effects, ..p.clone() }).unwrap();
            let (mut heard, mut told) = (Vec::new(), Vec::new());
            for _ in 0..40 {
                let frames = dice.roll(3000) as usize;
                let exit = [
                    LoopExit::AtLoopEnd,
                    LoopExit::AtNextMark { crossfade_frames: 30 },
                    LoopExit::Immediate { crossfade_frames: 0 },
                ][dice.roll(3) as usize];
                let time = Duration::from_millis(u64::from(dice.roll(30)));
                let level = dice.roll(100) as f32 / 100.0;
                match dice.roll(16) {
                    0 | 1 => ctl.pause(id),
                    2..5 => ctl.resume(id),
                    5 if dice.roll(3) == 0 => ctl.stop(id),
                    6 if dice.roll(3) == 0 => ctl.fade_out(id, time, Curve::LINEAR),
                    7 => ctl.ramp(id, level, time, Curve::S, false),
                    8 => ctl.exit_loop(id, exit, false, dice.roll(2) == 0),
                    9 => ctl.seek(id, frames, 50),
                    10 => ctl.speed_to(id, 0.7 + level, 0.7 + level, time, Curve::LINEAR),
                    11 if dice.roll(3) == 0 => ctl.set_speed(id, 1.0, 1.2),
                    12 => ctl.hold_fade(id, dice.roll(2) == 0),
                    13 => ctl.set_correction(id, 0.003 * (level - 0.5), time),
                    14 => ctl.shift(id, i64::from(dice.roll(300)) - 150, time),
                    _ => ctl.set_pan(id, level - 0.5),
                }
                .unwrap();
                let mut out = vec![0.0; (1 + dice.roll(700) as usize) * 2];
                mix.process(&mut out);
                heard.extend(out.iter().map(|sample| sample.to_bits()));
                let told_now = ctl.poll_events().filter_map(|e| match e {
                    Event::Position { .. } | Event::ChannelPeak { .. } | Event::SourceEnded(_) => None,
                    Event::Finished { .. } => Some("finished".to_owned()),
                    Event::LoopExited { last, .. } => Some(format!("exit {last}")),
                    Event::NearEnd(_) => Some("near".to_owned()),
                    Event::Started(_) => Some("started".to_owned()),
                    e => panic!("{e:?}"),
                });
                told.push(told_now.collect::<Vec<_>>());
            }
            (heard, told)
        };
        let (plain, idle) = (run(Vec::new()), run(idle()));
        assert_eq!(plain.1, idle.1, "events of {seed}");
        let differs = plain.0.iter().zip(&idle.0).position(|(a, b)| a != b);
        assert_eq!(differs, None, "sample of {seed}");
    }
}

/// The two in one: a stop at a loop exit in the middle of a block, and what follows it.
#[test]
fn an_exit_that_stops_does_so_at_its_frame() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(1000));
    p.loops = [vamp(10, 50)].into();
    p.effects = idle();
    let id = ctl.play(p).unwrap();
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, true).unwrap();
    let heard = left(&mut mix, 200);
    assert!((0..=50).all(|i| close(heard[i], i as f32 / 1000.0)), "{heard:?}");
    assert!(
        (50..60).all(|i| close(heard[i], i as f32 / 1000.0 * (1.0 - (i - 50) as f32 / 10.0))),
        "{heard:?}"
    );
    assert!(heard[60..].iter().all(|&s| s == 0.0));
    assert_eq!(ends(&mut ctl), "SF", "stopped, not ended");
}

#[test]
fn a_tail_rings_on_after_the_end_and_is_told_once() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = with_effects(50, 0.5, &[effect(1, echo(0.1))]);
    p.notify_before_end = Some(20);
    ctl.play(p).unwrap();
    assert!(left(&mut mix, 40).iter().all(|&s| s == 0.5));
    assert_eq!(ends(&mut ctl), "SN");
    let heard = left(&mut mix, 300);
    assert_eq!(ends(&mut ctl), "E", "in the callback of its last frame");
    let want = |i: usize| match i + 40 {
        0..50 | 100..150 => 0.5,
        200..250 => 0.25,
        300..340 => 0.125,
        _ => 0.0,
    };
    assert!(all_close(&heard, want), "{heard:?}");
    let rest = ring_out(&mut mix);
    assert!((1100..1700).contains(&rest.len()), "until it is quiet: {}", rest.len());
    assert_eq!(ends(&mut ctl), "F");
}

#[test]
fn effects_without_a_tail_end_with_the_source() {
    let (mut ctl, mut mix) = setup(2);
    ctl.play(with_effects(50, 0.5, &[effect(1, limiter(0.0))])).unwrap();
    left(&mut mix, 50);
    assert_eq!(ends(&mut ctl), "S");
    left(&mut mix, 1);
    assert_eq!((ends(&mut ctl).as_str(), mix.active_voices()), ("EF", 0));
    // Nor is there anything to wait for in one that has nothing to play.
    let mut empty = with_effects(50, 0.5, &[effect(1, echo(0.1))]);
    (empty.start, empty.paused) = (50, true);
    ctl.play(empty).unwrap();
    left(&mut mix, 1);
    assert_eq!((ends(&mut ctl).as_str(), mix.active_voices()), ("SEF", 0));
}

#[test]
fn stop_cuts_sound_and_tail_alike() {
    for (stop_at, before) in [(120, 0.5), (220, 0.25)] {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(with_effects(50, 0.5, &[effect(1, echo(0.1))])).unwrap();
        let heard = left(&mut mix, stop_at);
        assert!(close(heard[stop_at - 1], before));
        ctl.stop(id).unwrap();
        let heard = left(&mut mix, 30);
        assert!(all_close(&heard, |i| before * (1.0 - i as f32 / 10.0).max(0.0)), "{heard:?}");
        assert_eq!((ends(&mut ctl).as_str(), mix.active_voices()), ("SEF", 0));
    }
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(with_effects(500, 0.5, &[effect(1, echo(0.02))])).unwrap();
    left(&mut mix, 5);
    ctl.stop(id).unwrap();
    let heard = left(&mut mix, 100);
    assert!(all_close(&heard, |i| 0.5 * (1.0 - i as f32 / 10.0).max(0.0)), "{heard:?}");
    assert_eq!(ends(&mut ctl), "SF", "stopped before its end");
}

#[test]
fn a_tail_can_be_faded_and_turned_down() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(with_effects(100, 0.5, &[effect(1, echo(0.1))])).unwrap();
    left(&mut mix, 200);
    // 0.25 from here on, then 0.125.
    ctl.fade_out(id, Duration::from_millis(100), Curve::LINEAR).unwrap();
    let heard = left(&mut mix, 150);
    assert!(all_close(&heard, |i| 0.25 * (1.0 - i as f32 / 100.0).max(0.0)), "{heard:?}");
    assert_eq!(ends(&mut ctl), "SEF");
}

#[test]
fn a_pause_holds_sound_and_tail() {
    for pause_at in [5, 130] {
        let straight = {
            let (mut ctl, mut mix) = setup(2);
            ctl.play(with_effects(50, 0.5, &[effect(1, echo(0.1))])).unwrap();
            left(&mut mix, 400)
        };
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(with_effects(50, 0.5, &[effect(1, echo(0.1))])).unwrap();
        left(&mut mix, pause_at);
        ctl.pause(id).unwrap();
        // It ends in the middle of the block.
        let blend = left(&mut mix, 200);
        assert!(all_close(&blend, |i| straight[pause_at + i] * (1.0 - i as f32 / 10.0).max(0.0)));
        assert!(left(&mut mix, 1000).iter().all(|&s| s == 0.0));
        ctl.resume(id).unwrap();
        let on = left(&mut mix, 200);
        let want = |i: usize| straight[pause_at + 10 + i] * (i as f32 / 10.0).min(1.0);
        assert!(all_close(&on, want), "from {pause_at}: {on:?}");
    }
}

#[test]
fn a_jump_while_paused_leaves_no_tail_of_the_old_place() {
    for paused in [true, false] {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play({
            let mut p = clicks(2000, &[(10, 1.0)], Sends::NONE);
            (p.out, p.effects) = (VoiceOut::Direct(0), vec![effect(1, echo(0.1))]);
            p
        });
        let id = id.unwrap();
        left(&mut mix, 50);
        if paused {
            ctl.pause(id).unwrap();
            left(&mut mix, 20);
        }
        ctl.seek(id, 1000, 0).unwrap();
        ctl.resume(id).unwrap();
        let rings = left(&mut mix, 300).iter().any(|&s| s != 0.0);
        assert_eq!(rings, !paused);
    }
}

/// The sound is blended in only behind the effects, so they must not hear it begin at once.
/// Another time set on a paused voice holds from the first frame of the place it jumps to, though it would blend over to it
/// if it played on from where it is.
#[test]
fn a_time_changed_while_paused_is_there_after_a_jump() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = clicks(2000, &[(1012, 1.0)], Sends::NONE);
    (p.out, p.effects) = (VoiceOut::Direct(0), vec![effect(1, echo(0.02))]);
    let id = ctl.play(p).unwrap();
    left(&mut mix, 50);
    ctl.pause(id).unwrap();
    left(&mut mix, 20);
    ctl.set_effects(EffectTarget::Voice(id), &[effect(1, echo(0.2))]).unwrap();
    ctl.seek(id, 1000, 0).unwrap();
    ctl.resume(id).unwrap();
    let heard = left(&mut mix, 300);
    assert!(all_close(&heard, |i| if [12, 212].contains(&i) { 1.0 } else { 0.0 }), "{heard:?}");
}

#[test]
fn what_a_resume_blends_in_comes_back_as_an_echo_without_a_click() {
    for added in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        let effects = [effect(1, bell(100.0, 0.0)), effect(2, echo(0.1))];
        let mut p = with_effects(1000, 0.5, if added { &effects[..1] } else { &effects });
        p.paused = !added;
        let id = ctl.play(p).unwrap();
        left(&mut mix, 50);
        if added {
            ctl.pause(id).unwrap();
            left(&mut mix, 50);
            ctl.set_effects(EffectTarget::Voice(id), &effects).unwrap();
        }
        ctl.resume(id).unwrap();
        let heard = left(&mut mix, 150);
        let blend = |from: usize, i: usize| (i.saturating_sub(from) as f32 / 10.0).min(1.0);
        assert!(all_close(&heard, |i| 0.5 * blend(0, i) + 0.5 * blend(99, i)), "{heard:?}");
    }
}

#[test]
fn what_makes_no_sense_in_a_tail_is_ignored() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = with_effects(50, 0.5, &[effect(1, echo(0.1))]);
    p.loops = [LoopRegion { repeats: Some(0), ..vamp(10, 20) }].into();
    let id = ctl.play(p).unwrap();
    left(&mut mix, 60);
    ctl.seek(id, 0, 0).unwrap();
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, true, true).unwrap();
    ctl.set_speed(id, 2.0, 1.0).unwrap();
    let heard = left(&mut mix, 100);
    assert!(all_close(&heard, |i| if (40..90).contains(&i) { 0.5 } else { 0.0 }), "{heard:?}");
    assert!(!ends(&mut ctl).contains('F'));
}

#[test]
fn a_varispeed_or_stretched_voice_keeps_its_echo_times_and_gives_its_stretcher_back() {
    let (mut ctl, mut mix) = setup_hz(1);
    let run = |ctl: &mut Controller, mix: &mut Mixer, pitch: f32| {
        let mut p = VoiceParams::new(sine_buffer(1000.0, 0.2));
        (p.rate, p.pitch) = (2.0, pitch);
        p.effects = vec![effect(
            1,
            EffectKind::Delay { time: 0.3, feedback: 0.0, high_cut: 20_000.0, ping_pong: false }
                .mixed(1.0, 1.0),
        )];
        ctl.play(p).unwrap();
        let (mut heard, mut ended_at) = (Vec::new(), 0);
        while heard.len() < 24_000 {
            heard.extend(left(mix, 480));
            for e in ctl.poll_events() {
                assert!(!matches!(e, Event::NoStretcher(_)));
                if matches!(e, Event::SourceEnded(_)) {
                    ended_at = heard.len();
                }
            }
        }
        (heard, ended_at)
    };
    for (pitch, freq) in [(2.0, 2000.0), (1.0, 1000.0), (1.0, 1000.0)] {
        // (The second stretched one plays while the first still rings.)
        let (heard, ended_at) = run(&mut ctl, &mut mix, pitch);
        let from = heard.iter().position(|s| s.abs() > 0.1).unwrap();
        assert!((3000..6500).contains(&(ended_at - from)), "ended after {}", ended_at - from);
        assert!(rms(&heard[from + 1000..from + 3500]) > 0.25);
        assert!((frequency_of(&heard[from + 1000..from + 3500]) / freq - 1.0).abs() < 0.03);
        assert!(rms(&heard[from + 7500..from + 13_500]) < 0.01, "between sound and echo");
        assert!(rms(&heard[from + 14_400 + 1000..][..2500]) > 0.25, "the echo at its time");
    }
}

#[test]
fn a_live_input_rings_on_when_its_cue_is_over() {
    let (mut ctl, mut mix) = setup_hz(0);
    let (mut writer, reader) = input_queue(InputSettings::new(HZ, 480));
    ctl.connect_input(0, reader).unwrap();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::live(HZ, 0, 4800)));
    p.effects = vec![effect(1, echo(0.2))];
    let mut heard = Vec::new();
    let mut started = false;
    for round in 0..100 {
        writer.push(&[0.5; 480 * 2]);
        // (Once the input flows.)
        if round == 20 {
            ctl.play(p.clone()).unwrap();
            started = true;
        }
        let out = left(&mut mix, 480);
        if started {
            heard.extend(out);
        }
    }
    let want = |i: usize| match i {
        0..4800 | 9600..14_400 => 0.5,
        19_200..24_000 => 0.25,
        28_800..33_600 => 0.125,
        _ => 0.0,
    };
    let differs =
        heard[..33_000].iter().enumerate().position(|(i, &s)| i % 4800 > 50 && (s - want(i)).abs() > 1e-3);
    assert_eq!(differs, None);
    assert_eq!(ends(&mut ctl), "SE");
}

#[test]
fn a_new_voice_takes_the_place_of_the_oldest_tail() {
    let (mut ctl, mut mix) = metered(3);
    let tail = |value| with_effects(50, value, &[effect(1, echo(0.1))]);
    let long = ctl.play(VoiceParams::new(constant_buffer(100_000, 0.0))).unwrap();
    let old = ctl.play(tail(0.5)).unwrap();
    left(&mut mix, 1);
    let new = ctl.play(tail(0.25)).unwrap();
    left(&mut mix, 119);
    let _ = ctl.poll_events().count();
    ctl.play(VoiceParams::new(constant_buffer(1000, 0.125))).unwrap();
    let heard = left(&mut mix, 20);
    assert!(all_close(&heard, |i| 0.125 + 0.25 + 0.5 * (1.0 - i as f32 / 10.0).max(0.0)), "{heard:?}");
    assert_eq!(finished(&mut ctl), [old]);
    // The next tail, then none is left.
    ctl.play(VoiceParams::new(constant_buffer(1000, 0.0))).unwrap();
    let refused = ctl.play(tail(0.5)).unwrap();
    left(&mut mix, 20);
    let mut gone = Vec::new();
    for e in ctl.poll_events() {
        match e {
            Event::Finished { id, .. } => gone.push((id, false)),
            Event::Rejected { id, effects, .. } => gone.push((id, effects.is_some())),
            _ => {}
        }
    }
    assert_eq!(gone, [(refused, true), (new, false)]);
    ctl.stop(long).unwrap();
}

/// All voices ring, and as many new ones start at once.
#[test]
fn every_tail_can_give_way_at_once() {
    let (mut ctl, mut mix) = setup(2);
    for _ in 0..64 {
        ctl.play(with_effects(10, 0.001, &[effect(1, echo(0.1))])).unwrap();
    }
    left(&mut mix, 50);
    for _ in 0..65 {
        ctl.play(VoiceParams::new(constant_buffer(1000, 0.001))).unwrap();
    }
    let freed = counting::allocations(|| mix.process(&mut [0.0; 40]));
    assert_eq!((freed, mix.active_voices()), (0, 64));
    let told = ends(&mut ctl);
    let count = |letter| told.chars().filter(|&c| c == letter).count();
    assert_eq!((count('S'), count('E'), count('F'), count('R')), (128, 64, 64, 1));
}

/// The largest step between two samples.
pub(super) fn steepest(heard: &[f32]) -> f32 {
    heard.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max)
}

/// Every change of a chain that sounds, on a voice and on a bus: nowhere a larger step than the sound has before or
/// after it.
#[test]
fn no_change_clicks() {
    let delay = |time, ping_pong, (dry, wet)| {
        EffectKind::Delay { time, feedback: 0.6, high_cut: 5000.0, ping_pong }.mixed(dry, wet)
    };
    let shape = |shape, freq, gain_db| {
        let mut bands = [None; MAX_BANDS];
        bands[2] = Some(Band { shape, freq, gain_db, q: 0.7 });
        EffectKind::Eq(bands).into()
    };
    let off = |id, settings| EffectParams { on: false, ..effect(id, settings) };
    let beside = |threshold_db| EffectSettings { dry: 1.0, wet: 0.5, ..compressor(threshold_db) };
    let knee = |knee_db| {
        let mut settings = compressor(-14.0);
        settings.set(EffectPart::Knee, knee_db);
        settings
    };
    let hearing = |[low_cut, high_cut]: [f32; 2]| {
        let mut settings = compressor(-30.0);
        settings.set(EffectPart::LowCut, low_cut);
        settings.set(EffectPart::HighCut, high_cut);
        settings
    };
    // (The first reflections of a louder room may add up with the sine.)
    let quiet = EffectSettings { wet: 0.1, ..reverb(1.0) };
    let changes: Vec<(&str, Vec<EffectParams>, Vec<EffectParams>)> = vec![
        ("eq gain", vec![effect(1, bell(300.0, -18.0))], vec![effect(1, bell(300.0, 12.0))]),
        ("eq frequency", vec![effect(1, bell(40.0, 3.0))], vec![effect(1, bell(9000.0, 3.0))]),
        ("bands", vec![effect(1, bell(300.0, 9.0))], vec![effect(1, shape(BandShape::LowShelf, 500.0, 9.0))]),
        (
            "shape",
            vec![effect(1, shape(BandShape::LowCut(2), 500.0, 0.0))],
            vec![effect(1, shape(BandShape::HighShelf, 100.0, 9.0))],
        ),
        (
            "slope",
            vec![effect(1, shape(BandShape::LowCut(1), 250.0, 0.0))],
            vec![effect(1, shape(BandShape::LowCut(8), 250.0, 0.0))],
        ),
        ("notch", vec![effect(1, bell(300.0, 6.0))], vec![effect(1, shape(BandShape::Notch, 300.0, 0.0))]),
        ("cut", vec![effect(1, shape(BandShape::HighCut(2), 100.0, 0.0))], vec![effect(1, bell(300.0, 0.0))]),
        (
            "delay time",
            vec![effect(1, delay(0.1, false, (1.0, 1.0)))],
            vec![effect(1, delay(0.013, false, (1.0, 1.0)))],
        ),
        (
            "longer delay",
            vec![effect(1, delay(0.1, false, (1.0, 1.0)))],
            vec![effect(1, delay(0.7, false, (1.0, 1.0)))],
        ),
        (
            "ping-pong",
            vec![effect(1, delay(0.1, false, (1.0, 1.0)))],
            vec![effect(1, delay(0.1, true, (1.0, 1.0)))],
        ),
        (
            "mix",
            vec![effect(1, delay(0.1, false, (1.0, 0.0)))],
            vec![effect(1, delay(0.1, false, (0.0, 1.0)))],
        ),
        ("reverb", vec![effect(1, reverb(0.3))], vec![effect(1, reverb(6.0))]),
        ("reverb on", vec![off(1, reverb(2.0))], vec![effect(1, reverb(2.0))]),
        ("reverb off", vec![effect(1, reverb(2.0))], vec![off(1, reverb(2.0))]),
        ("compressor", vec![effect(1, compressor(0.0))], vec![effect(1, compressor(-40.0))]),
        ("knee", vec![effect(1, knee(24.0))], vec![effect(1, knee(0.0))]),
        (
            "cuts of a detector",
            vec![effect(1, hearing([20.0, 20_000.0]))],
            vec![effect(1, hearing([900.0, 9000.0]))],
        ),
        ("key", vec![effect(1, compressor(-30.0))], vec![effect(1, keyed(-30.0, Key::Bus(0)))]),
        ("no key", vec![effect(1, keyed(-30.0, Key::Bus(0)))], vec![effect(1, keyed(-30.0, Key::Nothing))]),
        ("dry beside a compressor", vec![effect(1, compressor(-30.0))], vec![effect(1, beside(-30.0))]),
        ("compressor off", vec![effect(1, compressor(-30.0))], vec![off(1, compressor(-30.0))]),
        (
            "gate on",
            vec![off(1, gate(-40.0, -80.0, Key::Own))],
            vec![effect(1, gate(-40.0, -80.0, Key::Own))],
        ),
        (
            "gate on that closes",
            vec![off(1, gate(-10.0, -80.0, Key::Own))],
            vec![effect(1, gate(-10.0, -80.0, Key::Own))],
        ),
        (
            "gate threshold",
            vec![effect(1, gate(-40.0, -80.0, Key::Own))],
            vec![effect(1, gate(-10.0, -80.0, Key::Own))],
        ),
        (
            "range",
            vec![effect(1, gate(-10.0, -80.0, Key::Own))],
            vec![effect(1, gate(-10.0, -6.0, Key::Own))],
        ),
        (
            "gate key",
            vec![effect(1, gate(-40.0, -80.0, Key::Own))],
            vec![effect(1, gate(-40.0, -80.0, Key::Bus(5)))],
        ),
        (
            "expander on",
            vec![off(1, expander(3, -5.0, -80.0, Key::Own))],
            vec![effect(1, expander(3, -5.0, -80.0, Key::Own))],
        ),
        (
            "expander from an open gate",
            vec![effect(1, gate(-40.0, -80.0, Key::Own))],
            vec![effect(1, expander(4, 0.0, -80.0, Key::Own))],
        ),
        (
            "gate from an expander",
            vec![effect(1, expander(2, 0.0, -80.0, Key::Own))],
            vec![effect(1, gate(-10.0, -80.0, Key::Own))],
        ),
        (
            "ratio of an expander",
            vec![effect(1, expander(2, 0.0, -80.0, Key::Own))],
            vec![effect(1, expander(4, 0.0, -80.0, Key::Own))],
        ),
        ("limiter on", vec![off(1, limiter(-20.0))], vec![effect(1, limiter(-20.0))]),
        ("drive", vec![effect(1, lofi([0.0; 3]))], vec![effect(1, lofi([0.5, 0.0, 0.0]))]),
        ("less drive", vec![effect(1, lofi([1.0, 0.0, 0.0]))], vec![effect(1, lofi([0.1, 0.0, 0.0]))]),
        ("drive on", vec![off(1, lofi([0.7, 0.85, 0.0]))], vec![effect(1, lofi([0.7, 0.85, 0.0]))]),
        ("noise", vec![effect(1, lofi([0.0; 3]))], vec![effect(1, lofi([0.0, 0.9, 0.0]))]),
        ("samples", vec![effect(1, lofi([0.0; 3]))], vec![effect(1, grit([0.0; 3], 16.0, 20_000.0))]),
        ("bits", vec![effect(1, lofi([0.0; 3]))], vec![effect(1, grit([0.0; 3], 9.0, 40_000.0))]),
        (
            "grit on",
            vec![off(1, grit([0.5, 0.0, 0.0], 9.0, 20_000.0))],
            vec![effect(1, grit([0.5, 0.0, 0.0], 9.0, 20_000.0))],
        ),
        ("width", vec![effect(1, stereo(2.0, |_| {}))], vec![effect(1, stereo(0.0, |_| {}))]),
        (
            "swap",
            vec![effect(1, stereo(1.0, |_| {}))],
            vec![effect(1, stereo(2.0, |choices| choices.swap = true))],
        ),
        (
            "polarity",
            vec![effect(1, stereo(1.0, |_| {}))],
            vec![effect(1, stereo(1.0, |choices| choices.invert = [true, false]))],
        ),
        (
            "polarity on",
            vec![off(1, stereo(1.0, |choices| choices.invert = [true; 2]))],
            vec![effect(1, stereo(1.0, |choices| choices.invert = [true; 2]))],
        ),
        ("added", vec![], vec![effect(1, bell(300.0, 12.0)), effect(2, reverb(2.0))]),
        ("taken out", vec![effect(1, bell(300.0, 12.0)), effect(2, delay(0.1, true, (1.0, 1.0)))], vec![]),
        (
            "added in front",
            vec![effect(1, reverb(2.0))],
            vec![effect(2, bell(300.0, -12.0)), effect(1, reverb(2.0))],
        ),
        (
            "turned round",
            vec![effect(1, bell(300.0, 12.0)), effect(2, compressor(-30.0)), effect(3, quiet)],
            vec![effect(3, quiet), effect(2, compressor(-30.0)), effect(1, bell(300.0, 12.0))],
        ),
        ("delay added", vec![], vec![effect(1, delay(0.05, false, (1.0, 1.0)))]),
        (
            "delay on",
            vec![off(1, delay(0.05, false, (1.0, 1.0)))],
            vec![effect(1, delay(0.05, false, (1.0, 1.0)))],
        ),
        (
            "more memory",
            vec![effect(1, delay(0.4, false, (1.0, 1.0)))],
            vec![effect(1, delay(0.6, false, (1.0, 1.0)))],
        ),
        ("another kind", vec![effect(1, bell(300.0, 12.0))], vec![effect(1, delay(0.05, false, (1.0, 1.0)))]),
    ];
    for (name, before, after) in changes {
        for on_bus in [false, true] {
            let (mut ctl, mut mix) = setup_hz(0);
            ctl.set_matrix(pairs(1));
            let mut p = VoiceParams::new(sine_buffer(300.0, 4.0));
            (p.gain, p.out) = (0.2, VoiceOut::Busses(Sends::to(0, 1.0)));
            if !on_bus {
                p.effects = before.clone();
            }
            let voice = ctl.play(p).unwrap();
            let target = if on_bus { EffectTarget::Bus(0) } else { EffectTarget::Voice(voice) };
            ctl.set_effects(target, &before).unwrap();
            // (With the sine at its peak, also where the memory of a delay ends.)
            let start = left(&mut mix, HZ as usize + 40);
            ctl.set_effects(target, &after).unwrap();
            // Another change on top in the middle of the blend, and back.
            let mut change = left(&mut mix, 400);
            ctl.set_effects(target, &before).unwrap();
            change.extend(left(&mut mix, 300));
            ctl.set_effects(target, &after).unwrap();
            change.extend(left(&mut mix, HZ as usize));
            let end = left(&mut mix, HZ as usize);
            let calm = steepest(&start[HZ as usize / 2..]).max(steepest(&end));
            let step = steepest(&change).max((change[0] - start[start.len() - 1]).abs());
            assert!(step < calm * 1.6 + 0.001, "{name}, on a bus: {on_bus}: {step}, else {calm}");
        }
    }
}

/// An effect that stays keeps its tail when others come and go around it.
#[test]
fn a_change_around_an_effect_leaves_its_tail_alone() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(with_effects(50, 0.5, &[effect(1, echo(0.1)), effect(2, bell(100.0, 0.0))])).unwrap();
    left(&mut mix, 60);
    let target = EffectTarget::Voice(id);
    ctl.set_effects(target, &[effect(3, limiter(0.0)), effect(1, echo(0.1))]).unwrap();
    let heard = left(&mut mix, 190);
    let want = |i: usize| match i + 60 {
        100..150 => 0.5,
        200..250 => 0.25,
        _ => 0.0,
    };
    assert!(all_close(&heard, want), "{heard:?}");
    // Without any it is over at once.
    ctl.set_effects(target, &[]).unwrap();
    left(&mut mix, 60);
    assert_eq!((ends(&mut ctl).as_str(), mix.active_voices()), ("SEF", 0));
}

/// The whole list can be handed over at any time: only what differs is sent, and nothing to a voice that is gone.
#[test]
fn only_what_differs_is_sent() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(with_effects(1000, 0.5, &[effect(1, echo(0.1)), effect(2, bell(100.0, 3.0))])).unwrap();
    left(&mut mix, 10);
    let all = ctl.room();
    let sent = |ctl: &mut Controller, mix: &mut Mixer, target, effects: &[EffectParams]| {
        ctl.set_effects(target, effects).unwrap();
        let sent = all - ctl.room();
        left(mix, 10);
        let replaced = ctl.poll_events().filter(|e| matches!(e, Event::EffectsReplaced(_))).count();
        (sent, replaced)
    };
    let (voice, bus) = (EffectTarget::Voice(id), EffectTarget::Bus(3));
    let (a, b) = (effect(1, echo(0.1)), effect(2, bell(100.0, 3.0)));
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[a, b]), (0, 0));
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[a, effect(2, bell(100.0, 4.0))]), (1, 0));
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[effect(1, echo(0.4)), b]), (2, 0), "the memory is enough");
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[effect(1, echo(3.0)), b]), (1, 1), "it is not");
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[b, a]), (1, 1));
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[b, a, b]), (0, 0), "each only once");
    assert_eq!(sent(&mut ctl, &mut mix, bus, &[]), (0, 0));
    assert_eq!(sent(&mut ctl, &mut mix, bus, &[a]), (1, 0), "there was none to replace");
    assert_eq!(sent(&mut ctl, &mut mix, bus, &[]), (1, 1));
    assert_eq!(sent(&mut ctl, &mut mix, EffectTarget::Bus(MAX_BUSSES), &[a]), (0, 0));
    // Its end is not known yet: what is made for it comes back.
    ctl.stop(id).unwrap();
    left(&mut mix, 20);
    ctl.set_effects(voice, &[a]).unwrap();
    left(&mut mix, 1);
    let told: Vec<_> = ctl.poll_events().collect();
    assert!(told.iter().any(|e| matches!(e, Event::EffectsReplaced(_))), "{told:?}");
    assert_eq!(sent(&mut ctl, &mut mix, voice, &[]), (0, 0), "gone");
}

#[test]
fn a_full_command_queue_changes_nothing_and_a_second_try_does() {
    let (mut ctl, mut mix) = setup(2);
    let before = [effect(1, bell(100.0, 3.0)), effect(2, limiter(0.0))];
    let id = ctl.play(with_effects(1000, 0.5, &before)).unwrap();
    while ctl.room() > 1 {
        ctl.stop(VoiceId(0)).unwrap();
    }
    let voice = EffectTarget::Voice(id);
    let after = [effect(1, bell(100.0, 6.0)), effect(2, limiter(-12.0))];
    assert!(ctl.set_effects(voice, &after).is_err());
    assert_eq!(ctl.room(), 1, "all or none");
    ctl.stop(VoiceId(0)).unwrap();
    assert!(ctl.set_effects(voice, &after[1..]).is_err());
    left(&mut mix, 100);
    let all = ctl.room();
    ctl.set_effects(voice, &after).unwrap();
    assert_eq!(all - ctl.room(), 2);
    assert!(close(left(&mut mix, 500)[499], db_to_gain(-12.0)));
}

#[test]
fn the_tail_of_a_bus_rings_on_after_a_stop_but_not_after_stop_all() {
    for all in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
        let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        left(&mut mix, 50);
        // Nothing of it was heard twice yet.
        if all {
            ctl.stop_all().unwrap()
        } else {
            ctl.stop(id).unwrap()
        }
        let heard = left(&mut mix, 400);
        let blend = |i: usize| (1.0 - i as f32 / 10.0).max(0.0);
        assert!(all_close(&heard[..10], |i| 0.5 * blend(i) * if all { blend(i) } else { 1.0 }), "{heard:?}");
        assert_eq!(heard[60], if all { 0.0 } else { 0.5 }, "{heard:?}");
        assert_eq!(heard[160], if all { 0.0 } else { 0.25 });
        assert_eq!(heard[10..].iter().all(|&s| s == 0.0), all);
        // What is played next sounds as ever.
        left(&mut mix, 3000);
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        assert!(left(&mut mix, 100).iter().all(|&s| s == 0.5));
    }
}

#[test]
fn stop_all_silences_a_tail_no_voice_feeds_any_more() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
    let mut p = sent(0.5, Sends::to(0, 1.0));
    p.end = Some(100);
    ctl.play(p).unwrap();
    assert_eq!(left(&mut mix, 220)[219], 0.25);
    ctl.stop_all().unwrap();
    let heard = left(&mut mix, 1000);
    assert!(all_close(&heard, |i| 0.25 * (1.0 - i as f32 / 10.0).max(0.0)), "{heard:?}");
    // One started a moment later is not held down.
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    assert!(left(&mut mix, 100).iter().all(|&s| s == 0.5));
}

/// What is still heard of a voice that begins in the callback of the stop leaves no echo either.
#[test]
fn a_voice_stopped_as_it_begins_leaves_no_tail_after_stop_all() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
    left(&mut mix, 50);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.stop_all().unwrap();
    let heard = left(&mut mix, 1000);
    assert!(heard[20..].iter().all(|&s| s == 0.0), "{heard:?}");
}

/// A voice that starts right after a stop of all: no jump where its bus's effects are cleared.
#[test]
fn a_voice_started_with_stop_all_comes_in_without_a_click() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 50);
    ctl.stop_all().unwrap();
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    let heard = left(&mut mix, 90);
    assert!(steepest(&heard) < 0.16, "{heard:?}");
    assert!(heard[20..].iter().all(|&s| s == 0.5), "{heard:?}");
}

#[test]
fn a_fade_of_all_silences_the_busses_when_it_is_over() {
    for (duration, again) in [(200, false), (0, false), (200, true)] {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        left(&mut mix, 350);
        ctl.fade_all(Duration::from_millis(duration), Curve::LINEAR).unwrap();
        let heard = left(&mut mix, 100);
        assert!(heard[..90].iter().all(|&s| s > 0.3), "it rings meanwhile: {heard:?}");
        if again {
            ctl.play(sent(0.25, Sends::to(0, 1.0))).unwrap();
            // The new one does not dip.
            assert!(left(&mut mix, 1000).iter().all(|&s| s >= 0.25));
        } else {
            // Up to the end of the block it ends in, then the blend.
            left(&mut mix, 100);
            left(&mut mix, 10);
            let rest = left(&mut mix, 1000);
            assert!(rest[10..].iter().all(|&s| s == 0.0), "{duration}: {rest:?}");
        }
    }
}

/// A voice runs out of data while everything fades, for so long that the echoes on its bus are gone, and is back before
/// the fade is over: what it sets off then ends with the fade. (It feeds the bus silence meanwhile. One that has not
/// begun yet, for lack of data, ends as the fade starts.)
#[test]
fn a_fade_of_all_silences_what_a_late_file_sets_off() {
    const BLOCK: usize = 64;
    const BLOCKS: usize = 160;
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
    let (buffer, data) = stream_buffer(3, &[0]);
    let mut voice = VoiceParams::new(buffer);
    voice.out = VoiceOut::Busses(Sends::to(0, 1.0));
    voice.start = stream::CHUNK_FRAMES - BLOCK;
    ctl.play(voice).unwrap();
    let mut blocks = |count: usize| -> Vec<f32> { (0..count).flat_map(|_| left(&mut mix, BLOCK)).collect() };
    assert!(blocks(1).iter().any(|&s| s > 0.0));
    // (At 1000 frames per second.)
    ctl.fade_all(Duration::from_millis((BLOCKS * BLOCK) as u64), Curve::LINEAR).unwrap();
    let starved = blocks(BLOCKS - 10);
    assert!(starved[starved.len() - BLOCK..].iter().all(|&s| s == 0.0), "its echoes are gone");
    for chunk in 1..3 {
        data.store(chunk, vec![0.5; stream::CHUNK_FRAMES * 2]);
    }
    assert!(blocks(9).iter().any(|&s| s > 0.02), "it is back");
    blocks(2);
    assert!(blocks(20)[20..].iter().all(|&s| s == 0.0));
}

/// The tail of a bus is silenced with the last voice, not a whole fade after the second press.
#[test]
fn a_second_fade_of_all_does_not_keep_a_bus_ringing() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, echo(0.1))]).unwrap();
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 350);
    for _ in 0..2 {
        ctl.fade_all(Duration::from_millis(200), Curve::LINEAR).unwrap();
        left(&mut mix, 100);
    }
    left(&mut mix, 100);
    assert!(left(&mut mix, 300).iter().all(|&s| s == 0.0));
}

/// A tail that has rung out leaves nothing that a longer delay time could bring back.
#[test]
fn a_bus_forgets_what_has_rung_out() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let short = |time| {
        [effect(1, EffectKind::Delay { time, feedback: 0.0, high_cut: 20_000.0, ping_pong: false }.into())]
    };
    ctl.set_effects(EffectTarget::Bus(0), &short(0.05)).unwrap();
    ctl.play(clicks(10, &[(5, 1.0)], Sends::to(0, 1.0))).unwrap();
    assert_eq!(left(&mut mix, 256).iter().sum::<f32>(), 1.0);
    left(&mut mix, 512);
    ctl.set_effects(EffectTarget::Bus(0), &short(0.4)).unwrap();
    ctl.play(sent(0.0, Sends::to(0, 1.0))).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&s| s == 0.0));
}

#[test]
fn effects_of_a_bus_come_before_its_fader() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_effects(EffectTarget::Bus(0), &[effect(1, limiter(-6.0))]).unwrap();
    ctl.set_bus(0, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    for _ in 0..3 {
        ctl.play(sent(0.9, Sends::to(0, 1.0))).unwrap();
    }
    let ceiling = db_to_gain(-6.0);
    assert!(all_close(&left(&mut mix, 500), |_| ceiling * 0.5));
}

/// Ducking hears a voice with its effects, and lowers it behind them.
#[test]
fn a_tail_still_feeds_its_duck_slot() {
    let (mut ctl, mut mix) = setup(4);
    let settings = DuckSettings {
        gain: 0.0,
        threshold: 0.1,
        release_threshold: 0.1,
        hold_frames: 0,
        attack_frames: 0,
        attack_curve: Curve::LINEAR,
        release_frames: 0,
        release_curve: Curve::LINEAR,
        low_cut: false,
    };
    ctl.set_duck_slot(0, settings).unwrap();
    let mut talking = with_effects(50, 0.5, &[effect(1, echo(0.4))]);
    talking.feeds = 1;
    ctl.play(talking).unwrap();
    let mut music = VoiceParams::new(constant_buffer(2000, 0.5));
    (music.out, music.obeys) = (VoiceOut::Direct(2), 1);
    ctl.play(music).unwrap();
    let music = channel(&mut mix, 2, 1000);
    assert!(music[256..300].iter().all(|&s| s == 0.0));
    assert!(music[400..600].iter().all(|&s| s == 0.5));
    assert!(music[400 + 256..400 + 300].iter().all(|&s| s == 0.0), "ducked by the echo");
}

/// Changes made at the same frames, rendered in callbacks of any length: the same sound (but for where a tail below
/// −90 dB is cut).
#[test]
fn the_length_of_a_callback_is_not_heard() {
    let run = |seed: u32| {
        let mut dice = Dice(seed.max(1));
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.set_matrix(pairs(1));
        let old = effect(4, grit([0.4, 0.95, 1.0], 16.0, 7000.0));
        let by_itself = keyed(-20.0, Key::Bus(0));
        let wide =
            |time: f32| effect(5, stereo(time * 40.0, |choices| choices.invert = [time > 0.03, false]));
        let bus =
            |time| [effect(1, echo(time)), effect(2, by_itself), effect(3, limiter(-3.0)), old, wide(time)];
        ctl.set_effects(EffectTarget::Bus(0), &bus(0.03)).unwrap();
        let mut p = VoiceParams::new(sine_buffer(440.0, 0.3));
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        p.effects = vec![
            effect(1, bell(400.0, 6.0)),
            effect(2, reverb(0.5)),
            effect(5, grit([0.7, 0.9, 1.0], 7.0, 11_000.0)),
            effect(6, keyed(-30.0, Key::Bus(0))),
            effect(7, gate(-16.0, -30.0, Key::Own)),
            effect(8, gate(-12.0, -20.0, Key::Bus(0))),
        ];
        let id = ctl.play(p).unwrap();
        let mut heard = Vec::new();
        for step in 0..12 {
            match step {
                2 => ctl.set_effects(
                    EffectTarget::Voice(id),
                    &[effect(1, bell(2000.0, -9.0)), effect(2, reverb(2.0))],
                ),
                3 => ctl.set_effects(EffectTarget::Bus(0), &bus(0.02)),
                4 => ctl.set_effects(
                    EffectTarget::Voice(id),
                    &[effect(2, reverb(1.0)), effect(1, bell(200.0, 3.0))],
                ),
                8 => ctl.set_effects(EffectTarget::Bus(0), &bus(0.04)[1..]),
                9 => ctl.stop_all(),
                _ => Ok(()),
            }
            .unwrap();
            let mut rest = 2500;
            while rest > 0 {
                let frames = if seed == 0 { rest } else { (1 + dice.roll(600) as usize).min(rest) };
                heard.extend(left(&mut mix, frames));
                rest -= frames;
            }
        }
        heard
    };
    let whole = run(0);
    assert!(rms(&whole[..20_000]) > 0.05);
    for seed in 1..10 {
        let parts = run(seed);
        let differs = whole.iter().zip(&parts).position(|(a, b)| (a - b).abs() > 1e-4);
        assert_eq!(differs, None, "{seed}");
    }
}

#[test]
fn effects_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = setup_hz(2);
    ctl.set_matrix(pairs(1));
    let mut dice = Dice(5);
    let any = |dice: &mut Dice| -> Vec<EffectParams> {
        let settings = |dice: &mut Dice| match dice.roll(8) {
            0 => bell(20.0 + dice.roll(9000) as f32, 6.0),
            1 => echo(0.01 + dice.roll(900) as f32 / 1000.0),
            2 => reverb(0.3),
            3 => keyed(-20.0, [Key::Own, Key::Bus(0), Key::Bus(1), Key::Nothing][dice.roll(4) as usize]),
            4 => grit([0.5, 0.9, 1.0], 3.0 + dice.roll(14) as f32, 1000.0 * (1 + dice.roll(40)) as f32),
            5 => gate(-20.0, -80.0, [Key::Own, Key::Bus(0), Key::Nothing][dice.roll(3) as usize]),
            6 => stereo(dice.roll(3) as f32, |choices| choices.invert = [dice.roll(2) > 0, false]),
            _ => limiter(-6.0),
        };
        (0..dice.roll(10))
            .map(|_| EffectParams { on: dice.roll(4) > 0, ..effect(u64::from(dice.roll(9)), settings(dice)) })
            .collect()
    };
    let mut voices = Vec::new();
    let mut out = vec![0.0; 1000 * 2];
    let (mut total, mut replaced, mut gone) = (0, 0, 0);
    for round in 0..150 {
        if round % 3 == 0 {
            let mut p = VoiceParams::new(sine_buffer(300.0, 0.1));
            p.out = VoiceOut::Busses(Sends::to(0, 0.1));
            p.effects = any(&mut dice);
            p.pitch = if round % 2 == 0 { 1.0 } else { 1.1 };
            voices.push(ctl.play(p).unwrap());
        }
        for &voice in voices.iter().rev().take(3) {
            ctl.set_effects(EffectTarget::Voice(voice), &any(&mut dice)).unwrap();
        }
        ctl.set_effects(EffectTarget::Bus(0), &any(&mut dice)).unwrap();
        if round % 20 == 19 {
            ctl.stop_all().unwrap();
        }
        let frames = 1 + dice.roll(1000) as usize;
        total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        assert!(out.iter().all(|s| s.is_finite()));
        for e in ctl.poll_events() {
            replaced += usize::from(matches!(e, Event::EffectsReplaced(_)));
            gone += usize::from(matches!(e, Event::Finished { effects: Some(_), .. }));
        }
    }
    assert_eq!(total, 0);
    assert!(replaced > 100 && gone > 20, "{replaced}, {gone}");
}

/// Nobody polls until the event queue is full: effects to be freed wait, and so does the end of a voice; each is told
/// once there is room.
#[test]
fn a_full_event_queue_loses_nothing() {
    let (mut ctl, mut mix) = metered(1);
    let silent = |frames| with_effects(frames, 0.0, &[effect(1, limiter(0.0))]);
    let id = ctl.play(silent(5)).unwrap();
    left(&mut mix, 1);
    // Each rejected voice takes a place; the last ones find none, just when the first voice comes to its end.
    for _ in 0..5 {
        (0..1000).for_each(|_| assert!(ctl.play(silent(1)).is_ok()));
        assert_eq!(counting::allocations(|| mix.process(&mut [0.0; 2])), 0);
    }
    assert!(ctl.room() < 1024, "the queue of events is full");
    for effects in [&[effect(1, limiter(0.0))][..], &[]] {
        ctl.set_effects(EffectTarget::Bus(0), effects).unwrap();
    }
    assert_eq!(counting::allocations(|| (0..20).for_each(|_| mix.process(&mut [0.0; 20]))), 0);
    assert_eq!(mix.active_voices(), 1, "it waits");
    let (mut told, mut replaced, mut started, mut over) = (String::new(), 0, 0, 0);
    for _ in 0..20 {
        for e in ctl.poll_events() {
            match e {
                Event::Started(_) => started += 1,
                Event::SourceEnded(ended) if ended == id => told.push('E'),
                Event::Finished { id: ended, .. } if ended == id => told.push('F'),
                Event::EffectsReplaced(_) => replaced += 1,
                _ => {}
            }
            over += usize::from(matches!(e, Event::Finished { .. } | Event::Rejected { .. }));
        }
        left(&mut mix, 10);
    }
    assert_eq!((told.as_str(), replaced, over), ("EF", 1, 5001));
    assert!(started >= 1);
}

/// What the effects reported to take away, by target and effect.
pub(super) fn reductions(ctl: &mut Controller) -> Vec<(EffectTarget, u64, f32)> {
    let one = |e| match e {
        Event::Reduction { target, effect, db } => Some((target, effect.0, (db * 100.0).round() / 100.0)),
        _ => None,
    };
    ctl.poll_events().filter_map(one).collect()
}

#[test]
fn what_is_taken_away_is_reported_until_it_is_nothing() {
    let (mut ctl, mut mix) = metered(8);
    let bus = EffectTarget::Bus(2);
    ctl.set_effects(bus, &[effect(7, bell(100.0, 0.0)), effect(8, limiter(-6.0))]).unwrap();
    let id = ctl.play({
        let mut p = sent(1.0, Sends::to(2, 1.0));
        p.end = Some(50);
        p.effects = vec![effect(1, limiter(-3.0)), effect(2, limiter(0.0))];
        p
    });
    let voice = EffectTarget::Voice(id.unwrap());
    left(&mut mix, 10);
    assert_eq!(reductions(&mut ctl), [(voice, 1, 3.0), (bus, 8, 3.0)]);
    left(&mut mix, 10);
    ctl.set_effects(
        bus,
        &[effect(7, bell(100.0, 0.0)), EffectParams { on: false, ..effect(8, limiter(-6.0)) }],
    )
    .unwrap();
    assert_eq!(reductions(&mut ctl).len(), 2);
    (0..60).for_each(|_| drop(left(&mut mix, 10)));
    let told = reductions(&mut ctl);
    let zeros: Vec<_> = told.iter().filter(|report| report.2 == 0.0).collect();
    assert_eq!(zeros, [&(bus, 8, 0.0)], "once, and none of the voice that is gone: {told:?}");
}

/// What a compressor or limiter of a bus takes away is let go over its release also while nothing plays, not at once.
#[test]
fn a_bus_lets_go_over_its_release_in_silence() {
    let play = |ctl: &mut Controller, frames, value| {
        let mut p = sent(value, Sends::to(0, 1.0));
        p.end = Some(frames);
        ctl.play(p).unwrap();
    };
    // How loud a quiet sound is `after` as many frames of silence behind a loud one.
    let quiet = |settings, after: Option<usize>| {
        let (mut ctl, mut mix) = metered(8);
        ctl.set_matrix(pairs(1));
        ctl.set_effects(EffectTarget::Bus(0), &[effect(1, settings)]).unwrap();
        if let Some(after) = after {
            play(&mut ctl, 100, 1.0);
            left(&mut mix, 100);
            left(&mut mix, after);
        }
        play(&mut ctl, 1, 0.01);
        left(&mut mix, 1)[0]
    };
    for settings in [limiter(-12.0), compressor(-30.0)] {
        let rested = quiet(settings, None);
        let (soon, later) = (quiet(settings, Some(10)), quiet(settings, Some(40)));
        assert!(soon < later && later < rested * 0.95, "{soon} {later} {rested}");
        assert_eq!(quiet(settings, Some(5000)), rested, "all is let go of");
    }
}

/// Switched off within a blend and at once faded out in less, the sides are there when the fade is.
#[test]
fn a_stereo_that_goes_faster_than_it_began_to_does_not_click() {
    let (mut ctl, mut mix) = setup_hz(2);
    let inverted = |on| EffectParams { on, ..effect(1, stereo(1.0, |choices| choices.invert = [true; 2])) };
    let p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![0.5; 96_000])));
    let id = ctl.play(VoiceParams { effects: vec![inverted(true)], ..p }).unwrap();
    let mut out = vec![0.0; 2000];
    mix.process(&mut out);
    ctl.set_effects(EffectTarget::Voice(id), &[inverted(false)]).unwrap();
    let parts = [EffectPart::On].into_iter().collect();
    let faster =
        EffectMove { effect: EffectId(1), parts, time: Duration::from_millis(5), curve: Curve::LINEAR };
    ctl.fade_effects(EffectTarget::Voice(id), &[inverted(false)], &[faster]).unwrap();
    let mut out = vec![0.0; 4000];
    mix.process(&mut out);
    let step = out.windows(3).map(|sides| (sides[2] - sides[0]).abs()).fold(0.0, f32::max);
    assert!(step < 0.01, "{step}");
    assert_eq!(out.last(), Some(&0.5));
}

/// A value put elsewhere in the last moment of a sound is there when the next one begins: the short blend to it goes on in
/// the silence between them.
#[test]
fn a_blend_ends_in_silence() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let bus = EffectTarget::Bus(0);
    ctl.set_effects(bus, &[effect(1, EffectKind::Eq([None; MAX_BANDS]).mixed(0.0, 1.0))]).unwrap();
    let mut short = sent(0.5, Sends::to(0, 1.0));
    short.end = Some(100);
    ctl.play(short).unwrap();
    // In short callbacks, as the bus is fed for the whole of the last one.
    (0..12).for_each(|_| drop(left(&mut mix, 8)));
    ctl.set_effect_ramp(bus, EffectId(1), EffectPart::Wet, Ramp::constant(0.25)).unwrap();
    (0..50).for_each(|_| drop(left(&mut mix, 8)));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    let heard = left(&mut mix, 50);
    assert!(heard.iter().all(|&s| (s - 0.125).abs() < 1e-6), "{heard:?}");
}
