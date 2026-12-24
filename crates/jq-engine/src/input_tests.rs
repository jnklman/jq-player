//! Live inputs: what a capture thread would deliver is pushed by a simulated clock, at its own rate and in its own
//! packets, between the callbacks of the output.

use std::sync::Arc;
use std::time::Duration;

use crate::tests::counting;
use crate::*;

const HZ: u32 = 48_000;
/// Sample values that count frames: exact, and below full scale for minutes.
const STEP: f32 = 1.0 / (1 << 24) as f32;

/// A device that captures: its packets come when its clock says.
struct Device {
    engine_rate: f64,
    writer: InputWriter,
    rate: f64,
    packet: usize,
    /// Packets come so many output frames late, one after the other from this list.
    late: Vec<f64>,
    signal: Box<dyn Fn(u64) -> f32>,
    packets: u64,
    /// Output frames since it began.
    now: f64,
}

/// Numbered frames.
fn numbers(at: u64) -> f32 {
    at as f32 * STEP
}

impl Device {
    /// Connected to `slot`; its clock is `ppm` faster than its nominal `rate` against the output's.
    fn new(
        ctl: &mut Controller,
        slot: usize,
        (rate, ppm, packet): (u32, f64, usize),
        signal: impl Fn(u64) -> f32 + 'static,
    ) -> Self {
        let (writer, reader) = input_queue(InputSettings::new(rate, packet));
        ctl.connect_input(slot, reader).unwrap();
        let rate = f64::from(rate) * (1.0 + ppm * 1e-6);
        let engine_rate = f64::from(ctl.config().sample_rate);
        let signal = Box::new(signal);
        Self { writer, engine_rate, rate, packet, late: vec![0.0], signal, packets: 0, now: 0.0 }
    }

    /// Everything captured by now.
    fn deliver(&mut self) {
        loop {
            let captured = (self.packets + 1) * self.packet as u64;
            let late = self.late[self.packets as usize % self.late.len()];
            if captured as f64 / self.rate * self.engine_rate + late > self.now + 1e-6 {
                break;
            }
            let from = self.packets * self.packet as u64;
            let samples: Vec<f32> = (from..captured)
                .flat_map(|at| {
                    let s = (self.signal)(at);
                    [s, -s]
                })
                .collect();
            self.writer.push(&samples);
            self.packets += 1;
        }
    }

    /// The input frame captured now.
    fn at(&self) -> f64 {
        self.now * self.rate / self.engine_rate
    }
}

fn setup() -> (Controller, Mixer) {
    engine(EngineConfig { stretchers: 1, ..EngineConfig::new(HZ, 4) })
}

/// Input frames in hand on average once a callback of the same length as the packet is read: the reserve of a packet
/// and 3 ms, 2 ms of blend and what the interpolation looks ahead.
const TARGET: usize = 480 + 144 + 96 + 18;

/// The numbers of the frames heard; silence is -1.
fn heard(left: &[f32]) -> Vec<i64> {
    left.iter().map(|&s| if s == 0.0 { -1 } else { (s / STEP).round() as i64 }).collect()
}

/// Whether the frames heard are whole ones, one after the other.
fn runs_on(left: &[f32]) -> bool {
    left.iter().all(|&s| s > 0.0 && (s / STEP).fract() == 0.0)
        && heard(left).windows(2).all(|w| w[1] == w[0] + 1)
}

/// The largest step between two samples.
fn step(left: &[f32]) -> f32 {
    left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

/// What was told about whether the inputs deliver.
fn news(ctl: &mut Controller) -> Vec<bool> {
    let live = |e| if let Event::InputLive { live, .. } = e { Some(live) } else { None };
    ctl.poll_events().filter_map(live).collect()
}

/// 48 kHz in packets of 10 ms, on slot 0.
fn plain(ctl: &mut Controller) -> Device {
    Device::new(ctl, 0, (HZ, 0.0, 480), numbers)
}

/// A voice on `slot`, until it is stopped, on the first pair.
fn live(slot: usize) -> VoiceParams {
    live_for(slot, AudioBuffer::ENDLESS)
}

fn live_for(slot: usize, frames: usize) -> VoiceParams {
    VoiceParams::new(Arc::new(AudioBuffer::live(HZ, slot, frames)))
}

/// Renders `frames` in callbacks of `callback`; the left channel.
fn run(mix: &mut Mixer, device: &mut Device, frames: usize, callback: usize) -> Vec<f32> {
    let mut left = Vec::with_capacity(frames);
    let mut out = vec![0.0; callback * mix.channels()];
    while left.len() < frames {
        let n = callback.min(frames - left.len());
        device.deliver();
        let out = &mut out[..n * mix.channels()];
        mix.process(out);
        left.extend(out.chunks(mix.channels()).map(|f| f[0]));
        device.now += n as f64;
    }
    left
}

#[test]
fn an_input_without_drift_comes_out_as_it_is_whatever_the_callbacks() {
    for callback in [1, 64, 100, 256, 480, 960, 1920] {
        let (mut ctl, mut mix) = setup();
        let mut input = plain(&mut ctl);
        ctl.play(live(0)).unwrap();
        run(&mut mix, &mut input, 9_600, callback);
        let out = run(&mut mix, &mut input, 19_200, callback);
        assert!(runs_on(&out), "{callback}");
        // The latency: from the capture of a frame to its place in the output.
        let late = input.at() as i64 - 1 - heard(&out)[19_199];
        let swing = 480usize.saturating_sub(callback) / 2;
        // (The packet that was enough may have come up to a callback before it was seen.)
        let most = (TARGET + callback + swing + callback % 480) as i64;
        assert!((most - 480..=most).contains(&late), "{callback}: {late}, at most {most}");
        assert_eq!(news(&mut ctl), [true]);
    }
}

#[test]
fn both_sides_of_an_input_are_kept_apart_and_frames_can_be_made_on_the_way() {
    let (mut ctl, mut mix) = setup();
    let (mut writer, reader) = input_queue(InputSettings::new(HZ, 480));
    ctl.connect_input(0, reader).unwrap();
    ctl.play(live(0)).unwrap();
    // Channels 2 and 1 of three.
    let device: Vec<f32> = (0..3000).flat_map(|_| [0.25, -0.5, 0.9]).collect();
    assert_eq!(writer.push_frames(device.chunks(3).map(|f| [f[1], f[0]])), 0);
    let mut out = vec![0.0; 480 * 4];
    mix.process(&mut out);
    assert_eq!(out[479 * 4..], [-0.5, 0.25, 0.0, 0.0]);
}

/// At a low rate, as the interpolation takes its time in a debug build; all times of the control loop are in seconds.
#[test]
fn drifting_clocks_are_followed_without_a_gap_or_a_growing_delay() {
    let rate = 8_000;
    let tone = |at: u64| (at as f64 * 0.1).sin() as f32 * 0.5;
    for (nominal, packet, callback, ppm) in [
        (rate, 80, 80, 500.0),
        (rate, 80, 80, -500.0),
        (rate, 80, 73, 500.0),
        (rate, 80, 73, -500.0),
        (rate, 80, 171, -500.0),
        (rate, 40, 80, -500.0),
        (rate, 80, 11, 100.0),
        (7_350, 80, 80, -500.0),
    ] {
        let case = format!("{nominal} Hz, {packet} into {callback}, {ppm} ppm");
        let (mut ctl, mut mix) = engine(EngineConfig::new(rate, 4));
        let mut input = Device::new(&mut ctl, 0, (nominal, ppm, packet), tone);
        // A real one is not on time.
        input.late = vec![0.0, 3.0, 1.0, 14.0, 0.0, 6.0, 2.0];
        ctl.play(VoiceParams::new(Arc::new(AudioBuffer::live(rate, 0, AudioBuffer::ENDLESS)))).unwrap();
        let mut delays = Vec::new();
        for second in 0..100 {
            let out = run(&mut mix, &mut input, 8_000, callback);
            if second == 0 {
                continue;
            }
            assert!(step(&out) < 0.0502 * f64::from(nominal) as f32 / rate as f32 * 1.1, "{case}");
            // Where in the input this is heard: the tone's phase over the last 1000 frames.
            let speed = 0.1 * input.rate / f64::from(rate);
            let (mut sin, mut cos) = (0.0, 0.0);
            for (i, &s) in out.iter().rev().take(1_000).enumerate() {
                let phase = 0.1 * input.at() - speed * (i + 1) as f64;
                sin += f64::from(s) * phase.sin();
                cos += f64::from(s) * phase.cos();
            }
            delays.push(-cos.atan2(sin) / 0.1);
        }
        // (The phase of a tone says only so much: a turn is 63 frames.)
        let mut last = delays[0];
        for delay in &mut delays {
            *delay += ((last - *delay) / 62.832).round() * 62.832;
            last = *delay;
        }
        let spread = |delays: &[f64]| {
            delays.iter().copied().fold(f64::MIN, f64::max) - delays.iter().copied().fold(f64::MAX, f64::min)
        };
        // Uncorrected it would be 400 frames, and grow.
        let packet = packet as f64;
        assert!(spread(&delays) < 1.2 * packet + 20.0, "{case}: {delays:.1?}");
        assert!(spread(&delays[60..]) < 0.8 * packet, "{case}: {delays:.1?}");
        // The speed heard, against the one captured: never more than the largest correction and the drift.
        let fastest = delays.windows(2).map(|w| (w[1] - w[0]).abs() / 8_000.0).fold(0.0, f64::max);
        assert!(fastest < 0.002, "{case}: {fastest}");
        assert_eq!(news(&mut ctl), [true], "{case}");
    }
}

#[test]
fn an_input_that_was_corrected_returns_to_whole_frames() {
    let rate = 8_000;
    let (mut ctl, mut mix) = engine(EngineConfig::new(rate, 4));
    let mut input = Device::new(&mut ctl, 0, (rate, 0.0, 80), numbers);
    ctl.play(VoiceParams::new(Arc::new(AudioBuffer::live(rate, 0, AudioBuffer::ENDLESS)))).unwrap();
    // The callbacks fall between the packets, so where it joins is not the average.
    let start = run(&mut mix, &mut input, 80_000, 73);
    assert!(!runs_on(&start[70_000..]), "corrected");
    run(&mut mix, &mut input, 1_600_000, 73);
    assert!(runs_on(&run(&mut mix, &mut input, 80_000, 73)));
    assert_eq!(news(&mut ctl), [true]);
}

#[test]
fn an_input_at_another_rate_keeps_its_pitch_and_level() {
    let tone =
        |rate: f64| move |at: u64| (std::f64::consts::TAU * 1000.0 * at as f64 / rate).sin() as f32 * 0.5;
    for (rate, packet) in [(44_100, 441), (96_000, 960), (16_000, 160)] {
        let (mut ctl, mut mix) = setup();
        let mut input = Device::new(&mut ctl, 0, (rate, 0.0, packet), tone(f64::from(rate)));
        ctl.play(live(0)).unwrap();
        run(&mut mix, &mut input, 24_000, 512);
        let out = run(&mut mix, &mut input, 48_000, 512);
        let crossings = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((999..=1001).contains(&crossings), "{rate}: {crossings}");
        let peak = out.iter().copied().fold(0.0, f32::max);
        assert!((peak - 0.5).abs() < 0.002, "{rate}: {peak}");
        assert!(step(&out) < 0.066, "{rate}");
        assert_eq!(news(&mut ctl), [true]);
    }
}

#[test]
fn a_dry_input_blends_out_refills_and_blends_back() {
    let (mut ctl, mut mix) = setup();
    let mut input = Device::new(&mut ctl, 0, (HZ, 0.0, 480), |_| 0.5);
    ctl.play(live(0)).unwrap();
    let start = run(&mut mix, &mut input, 4_800, 256);
    assert_eq!((start[0], start[4_799]), (0.0, 0.5));
    // One packet far too late, and those after it with it.
    input.late = vec![4_800.0];
    let mut out = run(&mut mix, &mut input, 24_000, 256);
    let silent = out.iter().filter(|s| **s == 0.0).count();
    assert!((4_000..5_600).contains(&silent), "{silent}");
    assert_eq!(out[23_999], 0.5);
    // 2 ms from one to the other, both ways.
    assert!(step(&start) <= 0.5 / 96.0 + 1e-6 && step(&out) <= 0.5 / 96.0 + 1e-6, "{}", step(&out));
    out.dedup();
    assert_eq!(out.len(), 2 * 96 + 1, "one gap");
    // Told at once, and that it is back once that holds.
    assert_eq!(news(&mut ctl), [true, false]);
    run(&mut mix, &mut input, 9_600, 256);
    assert_eq!(news(&mut ctl), [true]);
}

#[test]
fn an_input_that_keeps_breaking_off_is_told_once() {
    let (mut ctl, mut mix) = setup();
    let mut input = plain(&mut ctl);
    run(&mut mix, &mut input, 4_800, 480);
    // 100 ms, then nothing for 100 ms.
    input.late = (0..20).map(|i| if i < 10 { 0.0 } else { f64::from(20 - i) * 480.0 }).collect();
    run(&mut mix, &mut input, 480_000, 480);
    assert_eq!(news(&mut ctl), [true, false]);
}

#[test]
fn an_input_that_never_comes_is_told_after_half_a_second() {
    let (mut ctl, mut mix) = setup();
    let mut input = plain(&mut ctl);
    input.late = vec![1e12];
    run(&mut mix, &mut input, 23_900, 100);
    assert_eq!(news(&mut ctl), []);
    run(&mut mix, &mut input, 48_000, 100);
    assert_eq!(news(&mut ctl), [false]);
    // It comes after all, however long that took, and once more after as long a gap.
    for told in [&[true][..], &[false, true]] {
        input.late = vec![0.0];
        run(&mut mix, &mut input, 48_000, 480);
        assert_eq!(news(&mut ctl), told);
        input.late = vec![1e12];
        run(&mut mix, &mut input, 48_000, 480);
    }
}

#[test]
fn after_the_output_stood_still_only_what_is_new_is_heard() {
    // A quarter of a second fits into the queue, 10 seconds do not.
    for (stall, fits) in [(12_000.0, true), (480_000.0, false)] {
        let (mut ctl, mut mix) = setup();
        let mut input = plain(&mut ctl);
        ctl.play(live(0)).unwrap();
        let before = *heard(&run(&mut mix, &mut input, 9_600, 480)).last().unwrap();
        input.now += stall;
        let back = input.at() as i64;
        let out = run(&mut mix, &mut input, 9_600, 480);
        assert_eq!(input.writer.lost() == 0, fits);
        // It blends out from where it was,
        let first = heard(&out)[0];
        assert_eq!(first, before + 1);
        // then all that was too old is dropped. (Blending changes the numbers, so only from there on.)
        let level_end = if fits { 2 * 96 } else { 2_400 };
        assert!(runs_on(&out[level_end..]), "{stall}");
        let late = back + level_end as i64 - heard(&out)[level_end];
        assert!((0..=(TARGET + 960) as i64).contains(&late), "{stall}: {late}");
        assert_eq!(news(&mut ctl), [true], "no gap of the input");
    }
}

#[test]
fn a_stall_makes_no_click_whether_or_not_the_queue_overflows() {
    for stall in [3_000.0, 12_000.0, 100_000.0] {
        let (mut ctl, mut mix) = setup();
        let mut input = Device::new(&mut ctl, 0, (HZ, 0.0, 480), |_| 0.5);
        ctl.play(live(0)).unwrap();
        run(&mut mix, &mut input, 4_800, 480);
        input.now += stall;
        let out = run(&mut mix, &mut input, 9_600, 480);
        assert!(out.contains(&0.0) && step(&out) <= 0.5 / 96.0 + 1e-6, "{stall}: {}", step(&out));
        assert_eq!(out[9_599], 0.5);
    }
}

#[test]
fn a_replaced_connection_blends_over_and_comes_back() {
    let (mut ctl, mut mix) = setup();
    let mut first = Device::new(&mut ctl, 3, (HZ, 0.0, 480), |_| 0.5);
    ctl.play(live(3)).unwrap();
    run(&mut mix, &mut first, 4_800, 480);
    // Two in quick succession: the one between is skipped.
    let skipped = Device::new(&mut ctl, 3, (HZ, 0.0, 480), |_| 0.9);
    let mut second = Device::new(&mut ctl, 3, (HZ, 0.0, 480), |_| -0.25);
    let mut out = run(&mut mix, &mut second, 9_600, 480);
    assert_eq!((out[0], out[9_599]), (0.5, -0.25));
    assert!(step(&out) <= 0.5 / 96.0 + 1e-6);
    out.dedup();
    assert_eq!(out.len(), 2 * 96 + 1);
    assert!(first.writer.is_connected() && skipped.writer.is_connected(), "not freed on the audio thread");
    let (mut closed, mut told) = (0, Vec::new());
    for e in ctl.poll_events() {
        match e {
            Event::InputClosed { slot, .. } => closed += usize::from(slot == 3),
            Event::InputLive { slot, live } => told.push((slot, live)),
            _ => {}
        }
    }
    assert_eq!((closed, told), (2, vec![(3, true), (3, true)]));
    assert!(!first.writer.is_connected() && !skipped.writer.is_connected() && second.writer.is_connected());
}

#[test]
fn a_disconnected_input_leaves_its_voices_counting_in_silence_to_their_end() {
    let (mut ctl, mut mix) = setup();
    let mut input = Device::new(&mut ctl, 0, (HZ, 0.0, 480), |_| 0.5);
    let id = ctl.play(live_for(0, 9_600)).unwrap();
    run(&mut mix, &mut input, 4_800, 480);
    ctl.disconnect_input(0).unwrap();
    let out = run(&mut mix, &mut input, 4_799, 480);
    assert!(step(&out) <= 0.5 / 96.0 + 1e-6);
    assert!(out[96..].iter().all(|s| *s == 0.0));
    let ended = |ctl: &mut Controller| {
        ctl.poll_events().any(|e| matches!(e, Event::Finished { id: i, .. } if i == id))
    };
    assert!(!ended(&mut ctl) && mix.active_voices() == 1);
    assert!(!input.writer.is_connected());
    run(&mut mix, &mut input, 2, 2);
    assert!(ended(&mut ctl));
    // Neither an empty slot nor one there is not has anything to give back or to play.
    ctl.disconnect_input(0).unwrap();
    ctl.disconnect_input(MAX_INPUTS).unwrap();
    ctl.set_input_gain(MAX_INPUTS, 0.5).unwrap();
    let nowhere = Device::new(&mut ctl, usize::MAX, (HZ, 0.0, 480), numbers);
    ctl.play(live_for(0, 100)).unwrap();
    ctl.play(live_for(usize::MAX, 100)).unwrap();
    assert!(run(&mut mix, &mut input, 480, 480).iter().all(|s| *s == 0.0));
    let events: Vec<_> = ctl.poll_events().collect();
    let count = |is: fn(&Event) -> bool| events.iter().filter(|e| is(e)).count();
    assert_eq!(count(|e| matches!(e, Event::InputClosed { slot: usize::MAX, .. })), 1);
    assert_eq!(count(|e| matches!(e, Event::InputClosed { .. })), 1);
    assert_eq!(count(|e| matches!(e, Event::Finished { .. })), 2);
    drop(events);
    assert!(!nowhere.writer.is_connected());
}

#[test]
fn a_voice_is_live_from_its_first_frame_and_shares_the_input_with_others() {
    let (mut ctl, mut mix) = setup();
    let mut input = plain(&mut ctl);
    let latency = |out: &[f32], from: i64| from - heard(out)[0];
    run(&mut mix, &mut input, 9_600, 480);
    ctl.play(live(0)).unwrap();
    let from = input.at() as i64;
    let first = run(&mut mix, &mut input, 100, 100);
    assert!(runs_on(&first));
    assert!(latency(&first, from) <= (TARGET + 480) as i64, "nothing older than what is in reserve");
    // A second one, begun between two blocks, half as loud and on the other pair, plays the same frames.
    let mut p = live(0);
    (p.gain, p.out) = (0.5, VoiceOut::Direct(2));
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 380 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f[2] == f[0] * 0.5 && f[3] == f[1] * 0.5 && f[1] == -f[0] && f[0] > 0.0));
    assert_eq!(heard(&out)[0], heard(&first)[99] + 1);
}

#[test]
fn a_pause_keeps_the_time_and_never_plays_what_came_in_meanwhile() {
    let (mut ctl, mut mix) = setup();
    let mut input = plain(&mut ctl);
    let id = ctl.play(live_for(0, 48_000)).unwrap();
    let before = run(&mut mix, &mut input, 9_600, 480);
    let latency = input.at() as i64 - heard(&before)[9_599];
    ctl.pause(id).unwrap();
    let paused = run(&mut mix, &mut input, 24_000, 480);
    assert!(paused[..480].iter().any(|s| *s > 0.0) && paused[480..].iter().all(|s| *s == 0.0));
    ctl.poll_events().for_each(drop);
    ctl.resume(id).unwrap();
    let from = input.at() as i64;
    let after = run(&mut mix, &mut input, 480, 480);
    // The blend is that of any pause, on what is live then.
    for (i, s) in after.iter().enumerate() {
        let want = (from + 1 + i as i64 - latency) as f32 * STEP * (i as f32 / 480.0);
        assert!((s - want).abs() < 1e-6, "{i}: {s} {want}");
    }
    let mut rest = run(&mut mix, &mut input, 1_600, 480);
    assert!(runs_on(&rest));
    let frame = ctl
        .poll_events()
        .filter_map(|e| if let Event::Position { frame, .. } = e { Some(frame) } else { None });
    // (Reported every 1600 frames.)
    let (last, now) = (frame.last().unwrap(), 9_600 + 480 + 480 + 1_600);
    assert!((now - 2_080..=now).contains(&last), "the pause does not count: {last}");
    rest = run(&mut mix, &mut input, 48_000, 480);
    let played = rest.iter().filter(|s| **s != 0.0).count();
    assert_eq!(played, 48_000 - 9_600 - 480 - 480 - 1_600);
}

/// A voice on a constant input of 1, rendered once that runs; what `play` does with it.
fn on_steady(
    play: impl FnOnce(&mut Controller, &mut dyn FnMut(usize) -> Vec<f32>, &dyn Fn() -> VoiceParams),
) {
    let (mut ctl, mut mix) = setup();
    let mut input = Device::new(&mut ctl, 0, (HZ, 0.0, 480), |_| 1.0);
    run(&mut mix, &mut input, 4_800, 480);
    ctl.poll_events().for_each(drop);
    // (In callbacks that are no multiple of anything.)
    play(&mut ctl, &mut |frames| run(&mut mix, &mut input, frames, 331), &|| live(0));
}

/// A buffer of ones as long as a live voice of that duration.
fn file_like(p: &VoiceParams) -> VoiceParams {
    let ones = vec![1.0; p.buffer.frames() * 2];
    VoiceParams { buffer: Arc::new(AudioBuffer::from_interleaved_stereo(HZ, ones)), ..p.clone() }
}

#[test]
fn levels_fades_end_and_reports_are_those_of_a_file() {
    let mut p = live_for(0, 6_000);
    (p.gain, p.trim, p.pan) = (0.8, 0.5, 0.25);
    (p.fade_in_frames, p.end_fade_frames, p.end_blend_frames) = (1_000, 2_000, 480);
    (p.fade_in_curve, p.end_fade_curve) = (Curve::S, Curve::decibel(-60.0, Shape::S));
    p.notify_before_end = Some(1_500);
    let play = |live: bool| {
        let mut result = (Vec::new(), Vec::new());
        on_steady(|ctl, render, _| {
            let id = ctl.play(if live { p.clone() } else { file_like(&p) }).unwrap();
            let steps: [&dyn Fn(&mut Controller); 8] = [
                &|_| {},
                &|ctl| ctl.pause(id).unwrap(),
                &|ctl| ctl.resume(id).unwrap(),
                &|ctl| ctl.ramp(id, 0.4, Duration::from_millis(20), Curve::S, false).unwrap(),
                &|ctl| ctl.seek(id, 500, 480).unwrap(),
                &|ctl| ctl.seek(id, 3_900, 200).unwrap(),
                &|ctl| ctl.set_duck(id, 0.5, Duration::from_millis(5), Curve::LINEAR).unwrap(),
                &|_| {},
            ];
            for step in steps {
                step(ctl);
                result.0.extend(render(1_000));
                result.1.extend(ctl.poll_events().filter_map(|e| match e {
                    Event::Started(_) => Some("started".to_owned()),
                    Event::NearEnd(_) => Some("near end".to_owned()),
                    Event::Finished { .. } => Some("finished".to_owned()),
                    Event::Position { frame, gain, looping, pass, .. } => {
                        Some(format!("{frame} {gain:.4} {looping} {pass:?}"))
                    }
                    _ => None,
                }));
            }
        });
        result
    };
    let (live, file) = (play(true), play(false));
    assert_eq!(live.1, file.1);
    assert!(live.1.iter().any(|e| e == "near end") && live.1.last().unwrap() == "finished", "{:?}", live.1);
    let worst = live.0.iter().zip(&file.0).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-6, "{worst}");
    assert!(live.0.iter().any(|s| *s > 0.2));
}

#[test]
fn a_voice_can_begin_with_time_elapsed_and_paused() {
    on_steady(|ctl, render, _| {
        let mut p = live_for(0, 5_000);
        (p.start, p.paused, p.fade_in_frames) = (3_000, true, 4_000);
        let id = ctl.play(p).unwrap();
        assert!(render(2_000).iter().all(|s| *s == 0.0));
        ctl.seek(id, 2_000, 480).unwrap();
        ctl.resume(id).unwrap();
        let out = render(4_000);
        // Within the fade-in, after the blend of the resume.
        assert!((out[1_000] - 0.75).abs() < 1e-3 && out[2_500] == 1.0, "{}", out[1_000]);
        assert_eq!(out.iter().rposition(|s| *s != 0.0), Some(2_999));
        assert!(ctl.poll_events().any(|e| matches!(e, Event::Finished { .. })));
        // All of it elapsed: over at once.
        let mut p = live_for(0, 5_000);
        p.start = 5_000;
        ctl.play(p).unwrap();
        render(10);
        assert!(ctl.poll_events().any(|e| matches!(e, Event::Finished { .. })));
    });
}

#[test]
fn what_only_a_file_has_does_nothing_to_a_live_voice() {
    on_steady(|ctl, render, live| {
        let mut p = live();
        // (A loop past the end, marks in no order and a pitch apart from the rate would be refused or take a stretcher.)
        p.loops = [LoopRegion { start: 50, end: 10, repeats: None, delay: -5 }].into();
        p.marks = [5, 3].into();
        (p.rate, p.pitch, p.wait_frames, p.loop_crossfade_frames) = (2.0, 0.5, 100, 480);
        (p.notify_before_end, p.end_fade_frames) = (Some(48_000), 48_000);
        ctl.validate(&p).unwrap();
        let id = ctl.play(p).unwrap();
        let mut out = render(1_000);
        ctl.set_speed(id, 0.5, 2.0).unwrap();
        ctl.hold_speed(id, true).unwrap();
        ctl.freeze(id, Held::Speed).unwrap();
        ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 480 }, true, true).unwrap();
        ctl.seek_rearming(id, 1_000_000, 480).unwrap();
        out.extend(render(48_000));
        assert!(out.iter().all(|s| *s == 1.0));
        let mut frame = 0;
        for e in ctl.poll_events() {
            match e {
                Event::Position { frame: f, rate, pitch, looping, .. } => {
                    frame = f;
                    assert_eq!((rate, pitch, looping), (1.0, 1.0, false));
                }
                Event::Started(_) | Event::ChannelPeak { .. } | Event::InputPeak { .. } => {}
                Event::Frozen { rate, .. } => assert_eq!(rate, 1.0),
                e => panic!("{e:?}"),
            }
        }
        assert!((1_040_000..1_048_001).contains(&frame), "{frame}");
        // Far along, and to its end after all.
        ctl.seek(id, usize::MAX, 0).unwrap();
        render(10);
        assert!(ctl.poll_events().any(|e| matches!(e, Event::Finished { .. })));
    });
}

#[test]
fn a_live_voice_feeds_and_obeys_duck_slots_and_goes_to_busses() {
    on_steady(|ctl, render, live| {
        ctl.set_matrix(Matrix::new(Matrix::pair(0, 0)));
        let settings = DuckSettings {
            gain: 0.25,
            threshold: 0.5,
            release_threshold: 0.5,
            hold_frames: 1_200,
            attack_frames: 100,
            attack_curve: Curve::LINEAR,
            release_frames: 100,
            release_curve: Curve::LINEAR,
            low_cut: false,
        };
        ctl.set_duck_slot(0, settings).unwrap();
        let mut key = live();
        (key.feeds, key.out) = (1, VoiceOut::Direct(2));
        let key = ctl.play(key).unwrap();
        let mut p = live();
        (p.obeys, p.out) = (1, VoiceOut::Busses(Sends::to(0, 0.5)));
        ctl.play(p).unwrap();
        let out = render(1_000);
        assert!(out[..=256].iter().all(|s| *s == 0.5));
        assert!(out[356..].iter().all(|s| *s == 0.125));
        ctl.pause(key).unwrap();
        let out = render(4_800);
        assert_eq!((out[1_000], out[4_799]), (0.125, 0.5), "a paused voice feeds nothing");
    });
}

#[test]
fn an_input_has_a_smooth_gain_and_reports_its_peak_unheard_too() {
    let (mut ctl, mut mix) = setup();
    let peaks = |ctl: &mut Controller| -> Vec<(usize, f32, f32)> {
        let peak =
            |e| if let Event::InputPeak { slot, left, right } = e { Some((slot, left, right)) } else { None };
        ctl.poll_events().filter_map(peak).collect()
    };
    ctl.set_input_gain(5, 0.5).unwrap();
    let mut input = Device::new(&mut ctl, 5, (HZ, 0.0, 480), |_| 0.8);
    run(&mut mix, &mut input, 9_600, 480);
    assert_eq!(peaks(&mut ctl).last(), Some(&(5, 0.4, 0.4)));
    ctl.play(live(5)).unwrap();
    ctl.set_input_gain(5, 1.0).unwrap();
    let out = run(&mut mix, &mut input, 1_920, 480);
    assert!((out[480] - 0.6).abs() < 1e-3 && out[960] == 0.8 && step(&out) < 0.001);
    ctl.set_input_gain(5, f32::NAN).unwrap();
    run(&mut mix, &mut input, 9_600, 480);
    let reports = peaks(&mut ctl);
    assert_eq!(reports.iter().filter(|p| p.1 == 0.0).count(), 1, "silence once: {reports:?}");
    assert_eq!(reports.last(), Some(&(5, 0.0, 0.0)));
    // The gain stays with the slot, and a last 0 comes for a slot that is emptied.
    ctl.set_input_gain(5, 1.0).unwrap();
    run(&mut mix, &mut input, 4_800, 480);
    ctl.disconnect_input(5).unwrap();
    run(&mut mix, &mut input, 4_800, 480);
    assert_eq!(peaks(&mut ctl).last(), Some(&(5, 0.0, 0.0)));
}

#[test]
fn bad_samples_of_an_input_are_made_harmless() {
    for rate in [HZ, 44_100] {
        let (mut ctl, mut mix) = setup();
        let bad = |at| match at % 5_000 {
            100 => f32::NAN,
            2_000 => f32::INFINITY,
            4_000 => f32::NEG_INFINITY,
            _ => 0.5,
        };
        let mut input = Device::new(&mut ctl, 0, (rate, 0.0, 480), bad);
        ctl.set_matrix(Matrix::new(Matrix::pair(0, 0)));
        let mut p = live(0);
        p.out = VoiceOut::Busses(Sends::to(0, 1.0));
        ctl.play(p).unwrap();
        let out = run(&mut mix, &mut input, 48_000, 256);
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        let bad = out[9_600..].iter().filter(|s| (*s - 0.5).abs() > 0.01).count();
        assert!(bad < 27 * 70, "{rate}: {bad}");
        assert!(ctl.poll_events().all(|e| !matches!(e, Event::InputPeak { left, .. } if !left.is_finite())));
    }
}

#[test]
fn nonsense_settings_are_made_sane() {
    for (sample_rate, packet, reserve) in
        [(0, 0, 0), (u32::MAX, usize::MAX, usize::MAX), (HZ, 480, 0), (1, 1, 1)]
    {
        // (The highest rate would take gigabytes for its second of reserve.)
        let sample_rate = sample_rate.min(1_000_000);
        let (mut ctl, mut mix) = setup();
        let (mut writer, reader) = input_queue(InputSettings { sample_rate, packet, reserve });
        let settings = reader.settings();
        assert!(settings.sample_rate > 0 && settings.packet > 0 && settings.reserve * 2 >= settings.packet);
        ctl.connect_input(0, reader).unwrap();
        ctl.play(live(0)).unwrap();
        let mut out = vec![0.0; 480 * 4];
        for _ in 0..50 {
            writer.push(&[0.5; 961]);
            mix.process(&mut out);
            assert!(out.iter().all(|s| s.abs() <= 0.6));
        }
    }
}

#[test]
fn a_full_event_queue_delays_what_inputs_tell_and_give_back() {
    let (mut ctl, mut mix) = setup();
    let mut input = plain(&mut ctl);
    run(&mut mix, &mut input, 480, 480);
    // Nobody polls: voices that are over at once fill the queue, until one has to wait.
    let mut out = vec![0.0; 4];
    while mix.active_voices() == 0 {
        let mut p = live_for(0, 1);
        p.start = 1;
        ctl.play(p).unwrap();
        mix.process(&mut out);
    }
    let mut writers = Vec::new();
    for _ in 0..200 {
        writers.push(plain(&mut ctl).writer);
        mix.process(&mut out);
    }
    writers.push(input.writer);
    for _ in 0..200 {
        ctl.poll_events().for_each(drop);
        mix.process(&mut out);
    }
    assert_eq!(writers.iter().filter(|w| w.is_connected()).count(), 1, "all came back but the last");
}

#[test]
fn inputs_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = setup();
    let mut out = vec![0.0; 700 * 4];
    let mut total = 0;
    let samples = vec![0.5; 1_400];
    let ids: Vec<_> = (0..8).map(|slot| ctl.play(live(slot)).unwrap()).collect();
    let mut kept = Vec::new();
    for round in 0..40 {
        for slot in 0..MAX_INPUTS {
            let rate = if slot % 2 == 0 { HZ } else { 44_100 };
            match (slot + round) % 9 {
                0 => {
                    let (writer, reader) = input_queue(InputSettings::new(rate, 480));
                    kept.retain(|(s, _)| *s != slot);
                    kept.push((slot, writer));
                    ctl.connect_input(slot, reader).unwrap();
                }
                4 if round % 4 == 0 => ctl.disconnect_input(slot).unwrap(),
                _ => ctl.set_input_gain(slot, 0.1 * (round % 7) as f32).unwrap(),
            }
        }
        for &id in &ids {
            if round % 3 == 0 { ctl.pause(id) } else { ctl.resume(id) }.unwrap();
            ctl.seek(id, round * 100, 480).unwrap();
            ctl.speed_to(id, 0.5, 2.0, Duration::ZERO, Curve::LINEAR).unwrap();
        }
        for frames in [5, 700] {
            total += counting::allocations(|| {
                // Capturing does not either.
                for (slot, writer) in &mut kept {
                    // One breaks off, one overflows.
                    match *slot {
                        1 if round % 10 > 7 => {}
                        2 => drop((0..60).map(|_| writer.push(&samples)).max()),
                        _ => _ = writer.push(&samples[..frames * 2]),
                    }
                }
                mix.process(&mut out[..frames * 4]);
            });
        }
        ctl.poll_events().for_each(drop);
    }
    assert!(kept.iter().any(|(_, w)| w.lost() > 0));
    assert_eq!(total, 0);
}
