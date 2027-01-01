//! What goes out as LTC, read back as a receiver does: from its edges alone.

use jq_timecode::{Address, FrameRate};

use super::*;
use ltc::{Read, read};

mod ltc;

const CHANNELS: usize = 4;
const LTC: usize = 3;

struct Rig {
    ctl: Controller,
    mix: Mixer,
    hz: u32,
    rate: FrameRate,
}

impl Rig {
    fn new(hz: u32, rate: FrameRate) -> Self {
        let (mut ctl, mix) =
            engine(EngineConfig { stretchers: 1, prime_ratio: 16, ..EngineConfig::new(hz, CHANNELS) });
        ctl.set_ltc(Some(Ltc { channel: LTC, gain: 0.25 })).unwrap();
        ctl.set_matrix(Matrix::new(Matrix::pair(0, 0).into_iter().chain(Matrix::pair(0, 2))));
        Self { ctl, mix, hz, rate }
    }

    fn bit(&self) -> f64 {
        f64::from(self.hz) / self.rate.per_second() / 80.0
    }

    /// Timecode from `address` on at `frame` of the file.
    fn place(&self, frame: usize, address: &str) -> VoiceTimecode {
        let address = self.rate.frame_of(address.parse().unwrap()) as f64;
        let from = TimecodeFrom::Place { frame, address };
        VoiceTimecode { rate: self.rate, from, run_on: false, order: 1 }
    }

    fn silence(&self, secs: f64, timecode: VoiceTimecode) -> VoiceParams {
        let frames = (secs * f64::from(self.hz)) as usize;
        let buffer = Arc::new(AudioBuffer::silent(self.hz, frames));
        VoiceParams { timecode: Some(timecode), ..VoiceParams::new(buffer) }
    }

    fn line(&mut self, frames: usize) -> Vec<f32> {
        let mut line = Vec::with_capacity(frames);
        let mut out = vec![0.0; 480 * CHANNELS];
        while line.len() < frames {
            self.mix.process(&mut out);
            self.ctl.poll_events().for_each(drop);
            line.extend(out.iter().skip(LTC).step_by(CHANNELS));
        }
        line
    }

    fn words(&mut self, secs: f64) -> Vec<Read> {
        let line = self.line((secs * f64::from(self.hz)) as usize);
        read(&line, self.bit())
    }
}

/// Runs of addresses without a jump, as their first and last.
fn runs(rate: FrameRate, words: &[Read]) -> Vec<(String, String)> {
    let mut runs: Vec<(Address, Address)> = Vec::new();
    for word in words {
        match runs.last_mut() {
            Some((_, last)) if rate.address_of(rate.frame_of(*last) + 1) == word.address => {
                *last = word.address;
            }
            _ => runs.push((word.address, word.address)),
        }
    }
    runs.into_iter().map(|(from, to)| (from.to_string(), to.to_string())).collect()
}

fn run(from: &str, to: &str) -> (String, String) {
    (from.into(), to.into())
}

/// Each word stands where its frame is, in the first one and after hours.
#[test]
fn it_is_read_back_at_all_rates() {
    for hz in [44_100, 48_000, 96_000] {
        for rate in FrameRate::ALL {
            let mut rig = Rig::new(hz, rate);
            let p = rig.silence(4.0, rig.place(0, "00:59:58:00"));
            rig.ctl.play(p).unwrap();
            let words = rig.words(3.0);
            assert!(words.len() as f64 > 3.0 * rate.per_second() - 2.0, "{} at {hz}", rate.name());
            let first = rate.frame_of("00:59:58:00".parse().unwrap());
            for (i, word) in words.iter().enumerate() {
                assert_eq!(word.address, rate.address_of(first + i as i64), "{} at {hz}", rate.name());
                assert_eq!(word.drops, rate.drops());
                let at = i as f64 * f64::from(hz) / rate.per_second();
                assert!((word.from - at).abs() < 1.0, "{} at {hz}: {} for {at}", rate.name(), word.from);
            }
        }
    }
}

/// After `skipped` and the minutes played it is still where the music is, and the address is that of the time.
fn stays_with_the_music(skipped: usize, minutes: usize) {
    for (hz, rate) in [(44_100, FrameRate::F29_97Drop), (48_000, FrameRate::F23_976)] {
        let mut rig = Rig::new(hz, rate);
        let p = rig.silence(12.0 * 3600.0, rig.place(0, "22:30:00:00"));
        let skipped = skipped * hz as usize / 4800;
        rig.ctl.play(VoiceParams { start: skipped * 4800, ..p }).unwrap();
        let mut out = vec![0.0; 4800 * CHANNELS];
        let before = skipped + minutes * 60 * hz as usize / 4800;
        for _ in skipped..before {
            rig.mix.process(&mut out);
            rig.ctl.poll_events().for_each(drop);
        }
        let words = rig.words(1.0);
        assert!(words.len() > 20);
        let first = rate.frame_of("22:30:00:00".parse().unwrap());
        for word in words {
            let place = (before * 4800) as f64 + word.from;
            let frame = place * rate.per_second() / f64::from(hz);
            assert!((frame - frame.round()).abs() < 0.001, "{}: at {frame}", rate.name());
            assert_eq!(word.address, rate.address_of(first + frame.round() as i64));
        }
    }
}

#[test]
fn it_does_not_drift() {
    stays_with_the_music(0, 5);
    // (Where it is does not depend on what was before, so hours are as good as over.)
    stays_with_the_music(10 * 3600 + 7, 1);
}

/// The same for hours, one frame after the other.
#[test]
#[ignore = "takes a minute"]
fn it_does_not_drift_in_hours() {
    stays_with_the_music(0, 180);
}

/// A loop of two seconds after the first, three times.
fn looped(rig: &Rig, run_on: bool, delay: f64) -> VoiceParams {
    let at = |secs: f64| (secs * f64::from(rig.hz)) as i64;
    let region = delayed(at(1.0) as usize, at(3.0) as usize, Some(2), at(delay));
    let timecode = VoiceTimecode { run_on, ..rig.place(0, "01:00:00:00") };
    VoiceParams { loops: [region].into(), ..rig.silence(4.0, timecode) }
}

#[test]
fn a_loop_jumps_back_or_runs_on() {
    let rate = FrameRate::F25;
    for (run_on, delay, expected) in [
        (
            false,
            0.0,
            vec![
                run("01:00:00:00", "01:00:02:24"),
                run("01:00:01:00", "01:00:02:24"),
                run("01:00:01:00", "01:00:03:23"),
            ],
        ),
        // It stands in the silence between two passes, and goes on with the next one.
        (
            false,
            0.5,
            vec![
                run("01:00:00:00", "01:00:02:24"),
                run("01:00:01:00", "01:00:02:24"),
                run("01:00:01:00", "01:00:03:23"),
            ],
        ),
        (true, 0.0, vec![run("01:00:00:00", "01:00:07:23")]),
        (true, 0.5, vec![run("01:00:00:00", "01:00:08:23")]),
        (true, -0.5, vec![run("01:00:00:00", "01:00:06:23")]),
    ] {
        let mut rig = Rig::new(48_000, rate);
        let p = looped(&rig, run_on, delay);
        rig.ctl.play(p).unwrap();
        let words = rig.words(10.0);
        let mut got = runs(rate, &words);
        // The last word of a pass may lack its end: the block in which it goes back belongs to the next one.
        let close = |got: &str, want: &str| {
            let frame = |text: &str| rate.frame_of(text.parse().unwrap());
            (0..=1).contains(&(frame(want) - frame(got)))
        };
        assert_eq!(got.len(), expected.len(), "on {run_on}, delay {delay}: {got:?}");
        for (got, want) in got.iter_mut().zip(&expected) {
            assert!(
                got.0 == want.0 && close(&got.1, &want.1),
                "on {run_on}, delay {delay}: {got:?}, {want:?}"
            );
        }
    }
}

/// The place of each word of a loop that runs on, also through another way of playing the file.
#[test]
fn words_stand_where_the_music_is() {
    let rate = FrameRate::F25;
    for (speed, pitch) in [(0.9, 0.9), (1.25, 1.25), (0.8, 1.0)] {
        let mut rig = Rig::new(48_000, rate);
        let p = VoiceParams { rate: speed, pitch, ..looped(&rig, true, 0.0) };
        rig.ctl.play(p).unwrap();
        // (The stretcher begins a little later.)
        let line = rig.line(48_000 * 6);
        let words = read(&line, rig.bit() / f64::from(speed));
        assert!(words.len() > 100, "{} words at {speed}", words.len());
        assert_eq!(runs(rate, &words).len(), 1, "at {speed}: {:?}", runs(rate, &words));
        let length = 48_000.0 / 25.0 / f64::from(speed);
        for (i, word) in words.iter().enumerate() {
            let off = word.from - words[0].from - i as f64 * length;
            // (The stretcher takes the file in blocks of its own.)
            let most = if speed == pitch { 12.0 } else { 200.0 };
            assert!(off.abs() < most, "at {speed}: word {i} is {off} off");
        }
    }
}

#[test]
fn a_vamp_is_left_with_the_music_or_runs_on() {
    for run_on in [false, true] {
        let mut rig = Rig::new(48_000, FrameRate::F25);
        let timecode = VoiceTimecode { run_on, ..rig.place(0, "01:00:00:00") };
        let p = VoiceParams {
            loops: [LoopRegion { start: 0, end: 96_000, repeats: None, delay: 0 }].into(),
            ..rig.silence(4.0, timecode)
        };
        let id = rig.ctl.play(p).unwrap();
        let mut line = rig.line(48_000 * 5);
        // One second into the third pass, straight to what comes after it.
        rig.ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 480 }, false, false).unwrap();
        line.extend(rig.line(48_000 * 3));
        let runs = runs(FrameRate::F25, &read(&line, rig.bit()));
        if run_on {
            assert_eq!(runs.len(), 1, "{runs:?}");
            assert_eq!(runs[0].0, "01:00:00:00");
            assert!(runs[0].1.starts_with("01:00:06:2"), "{runs:?}");
        } else {
            let from: Vec<&str> = runs.iter().map(|run| run.0.as_str()).collect();
            assert_eq!(from, ["01:00:00:00", "01:00:00:00", "01:00:00:00", "01:00:02:00"]);
        }
    }
}

/// Left at once in the silence between two passes, what of that is over has run on.
#[test]
fn a_loop_left_in_its_silence_runs_on() {
    let mut rig = Rig::new(48_000, FrameRate::F25);
    let p = looped(&rig, true, 0.5);
    let id = rig.ctl.play(p).unwrap();
    // The first pass is over after 3 s.
    let mut line = rig.line(48_000 * 16 / 5);
    rig.ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    line.extend(rig.line(48_000 * 2));
    let runs = runs(FrameRate::F25, &read(&line, rig.bit()));
    assert_eq!(runs.len(), 1, "{runs:?}");
    // 3.2 s and the last second of the file.
    assert!(["01:00:04:03", "01:00:04:04"].contains(&runs[0].1.as_str()), "{runs:?}");
}

/// Jumps of all lengths: each leads to whole words of the new place, where that is heard, and never to another address.
#[test]
fn a_jump_leads_to_the_address_of_the_place() {
    let rate = FrameRate::F29_97;
    for to in [100, 48_000, 100_001, 300_000] {
        let mut rig = Rig::new(48_000, rate);
        let p = rig.silence(20.0, rig.place(1000, "10:00:00:00"));
        let id = rig.ctl.play(p).unwrap();
        rig.line(200_160);
        rig.ctl.seek(id, to, 480).unwrap();
        let line = rig.line(48_000);
        let words = read(&line, rig.bit());
        assert!(words.len() >= 27);
        let first = rate.frame_of("10:00:00:00".parse().unwrap()) as f64;
        for word in words {
            let frame = first + (to as f64 + word.from - 1000.0) * rate.per_second() / 48_000.0;
            assert!((frame - frame.round()).abs() < 0.001, "{to}: {frame}");
            assert_eq!(word.address, rate.address_of(frame.round() as i64), "{to}");
        }
    }
}

/// What loops have repeated counts no more after a jump, unless that stays within a later pass.
#[test]
fn a_jump_forgets_what_was_repeated() {
    for (to, expected) in [(2.0, "01:00:04:00"), (0.5, "01:00:00:13"), (3.5, "01:00:03:13")] {
        let mut rig = Rig::new(48_000, FrameRate::F25);
        let p = looped(&rig, true, 0.0);
        let id = rig.ctl.play(p).unwrap();
        // Into the second pass.
        rig.line(48_000 * 7 / 2);
        rig.ctl.seek(id, (to * 48_000.0) as usize, 0).unwrap();
        assert_eq!(rig.words(0.3)[0].address.to_string(), expected, "to {to}");
    }
}

/// A voice that takes over in a later pass, in the silence after one too, sends what the one before would.
#[test]
fn a_voice_goes_on_where_another_was() {
    for (run_on, delay) in [(true, 0.0), (true, 0.5), (false, 0.5)] {
        for secs in [0.5, 2.0, 3.25, 3.75, 4.5, 5.75] {
            let mut rig = Rig::new(48_000, FrameRate::F25);
            let p = looped(&rig, run_on, delay);
            rig.ctl.play(p.clone()).unwrap();
            let mut out = vec![0.0; 480 * CHANNELS];
            for _ in 0..(secs * 100.0) as usize {
                rig.mix.process(&mut out);
            }
            rig.ctl.poll_events().for_each(drop);
            let mut there = None;
            let at = (secs * 48_000.0) as u64;
            // (A report comes some 30 times a second.)
            let mut rest = Vec::new();
            while there.is_none() {
                rig.mix.process(&mut out);
                rest.extend(out.iter().skip(LTC).step_by(CHANNELS).copied());
                there = rig.ctl.poll_events().find_map(|event| match event {
                    Event::Position { at: told, frame, pass, gap, repeated, .. } if told >= at => {
                        Some((told, frame, pass, gap, repeated))
                    }
                    _ => None,
                });
            }
            let (_, frame, pass, gap, repeated) = there.unwrap();
            let words = rig.words(1.5);
            let mut other = Rig::new(48_000, FrameRate::F25);
            let mut loops = p.loops.to_vec();
            loops[0].repeats = Some(3 - pass.map_or(1, |pass| pass.pass));
            let start = if gap.is_some() { loops[0].start } else { frame };
            let p = VoiceParams {
                loops: loops.into(),
                start,
                pass: pass.map_or(1, |pass| pass.pass),
                gap: gap.unwrap_or(0),
                repeated,
                ..p
            };
            other.ctl.play(p).unwrap();
            let there = other.words(1.5);
            let end = |words: &[Read]| words.last().map(|word| (word.address, word.to.round() as i64));
            assert_eq!(end(&there), end(&words), "on {run_on}, delay {delay}, at {secs}");
        }
    }
}

/// It stands while the voice is paused and goes on from the same address.
#[test]
fn a_pause_holds_it() {
    let mut rig = Rig::new(48_000, FrameRate::F25);
    let p = rig.silence(20.0, rig.place(0, "01:00:00:00"));
    let id = rig.ctl.play(p).unwrap();
    rig.line(48_000);
    rig.ctl.pause(id).unwrap();
    rig.line(4800);
    assert!(rig.line(48_000).iter().all(|sample| *sample == 0.0));
    rig.ctl.resume(id).unwrap();
    assert_eq!(rig.words(1.0)[0].address.to_string(), "01:00:01:01");
}

/// The voice started last sends, also while it is paused, and gives it back where the one before is by then. None that only
/// waits for its GO takes it, nor does a tail keep it.
#[test]
fn the_last_one_started_sends() {
    let mut rig = Rig::new(48_000, FrameRate::F25);
    let first = rig.silence(60.0, rig.place(0, "01:00:00:00"));
    rig.ctl.play(first).unwrap();
    assert_eq!(rig.words(1.0)[0].address.to_string(), "01:00:00:00");
    let second = VoiceParams {
        paused: true,
        ..rig.silence(1.0, VoiceTimecode { order: 2, ..rig.place(0, "02:00:00:00") })
    };
    let id = rig.ctl.play(second).unwrap();
    assert!(rig.words(1.0)[0].address.to_string().starts_with("01:00:01:"));
    rig.ctl.resume(id).unwrap();
    let words = rig.words(0.5);
    assert_eq!(words[0].address.to_string(), "02:00:00:00");
    rig.ctl.pause(id).unwrap();
    rig.line(4800);
    assert!(rig.line(4800).iter().all(|sample| *sample == 0.0));
    rig.ctl.resume(id).unwrap();
    let words = rig.words(1.5);
    let runs = runs(FrameRate::F25, &words);
    assert!(runs[0].1.starts_with("02:00:00:2"), "{runs:?}");
    // 2.5 s and two pauses of 0.1 s after the first began, and what was left of the second.
    assert!(runs[1].0.starts_with("01:00:03:"), "{runs:?}");
    // As soon as the sound of one with effects is over.
    let effects = vec![EffectParams {
        id: EffectId(1),
        on: true,
        settings: EffectKind::Delay { time: 0.5, feedback: 0.8, high_cut: 5000.0, ping_pong: false }.into(),
    }];
    let tail = VoiceParams {
        effects,
        ..rig.silence(0.5, VoiceTimecode { order: 3, ..rig.place(0, "03:00:00:00") })
    };
    let tail = VoiceParams { buffer: sine_buffer(440.0, 0.5), ..tail };
    rig.ctl.play(tail).unwrap();
    let words = rig.words(1.0);
    assert!(words.iter().filter(|word| word.address.hours() == 3).count() <= 13);
    assert!(words.last().unwrap().to > 46_000.0);
}

/// By the clock it goes on whatever the file does, and little by little it follows a clock that runs differently.
#[test]
fn it_follows_the_clock() {
    let rate = FrameRate::F25;
    let mut rig = Rig::new(48_000, rate);
    let clock = |at: u64, address: f64| VoiceTimecode {
        rate,
        from: TimecodeFrom::Clock { at, address },
        run_on: false,
        order: 1,
    };
    rig.line(48_000);
    let p = rig.silence(f64::INFINITY, clock(48_000, 1000.0));
    let id = rig.ctl.play(p).unwrap();
    let words = rig.words(1.0);
    assert_eq!(rate.frame_of(words[0].address), 1000);
    // The card runs 200 ppm slow.
    let mut frames = 96_000;
    for second in 1..60 {
        let address = 1000.0 + 25.0 * f64::from(second) * 1.0002;
        rig.ctl.set_timecode(id, Some(clock(frames, address))).unwrap();
        let words = rig.words(1.0);
        assert!(words.len() >= 24 && runs(rate, &words).len() == 1);
        let last = words.last().unwrap();
        let wanted = address + last.from / 1920.0 - rate.frame_of(last.address) as f64;
        assert!(wanted.abs() < 0.01, "{wanted} off after {second} s");
        frames += 48_000;
    }
    // Paused it stands, and goes on at the time of then.
    rig.ctl.pause(id).unwrap();
    rig.line(480_000);
    rig.ctl.resume(id).unwrap();
    let words = rig.words(0.5);
    let gone = rate.frame_of(words[0].address) - 1000;
    assert!((1750..1754).contains(&gone), "{gone}");
}

/// Nothing else is heard on its channel, and nothing of it on another; without a channel everything is as ever.
#[test]
fn it_has_its_channel_for_itself() {
    let heard = |ltc: bool| {
        let mut rig = Rig::new(48_000, FrameRate::F25);
        if !ltc {
            rig.ctl.set_ltc(None).unwrap();
        }
        let timecode = Some(rig.place(0, "01:00:00:00"));
        let out = VoiceOut::Busses(Sends::to(0, 1.0));
        rig.ctl.play(VoiceParams { timecode, out, ..VoiceParams::new(sine_buffer(440.0, 0.5)) }).unwrap();
        let mut out = vec![0.0; 48_000 * CHANNELS];
        rig.mix.process(&mut out);
        out
    };
    let (with, without) = (heard(true), heard(false));
    for (with, without) in with.chunks(CHANNELS).zip(without.chunks(CHANNELS)) {
        assert_eq!(with[..LTC], without[..LTC]);
        assert!(with[LTC].abs() <= 0.25);
    }
    // (To the end of the sound: then the channel is silent.)
    assert!(with.chunks(CHANNELS).skip(24_100).all(|frame| frame[LTC] == 0.0));
    assert!(with.chunks(CHANNELS).skip(10).take(20_000).filter(|frame| frame[LTC] == 0.0).count() < 2000);
}

#[test]
fn it_allocates_nothing() {
    let mut rig = Rig::new(48_000, FrameRate::F29_97Drop);
    let p = looped(&rig, true, 0.1);
    let id = rig.ctl.play(p).unwrap();
    let mut out = vec![0.0; 480 * CHANNELS];
    let made = counting::allocations(|| {
        for _ in 0..1000 {
            rig.mix.process(&mut out);
        }
    });
    rig.ctl.set_timecode(id, None).unwrap();
    rig.ctl.set_ltc(None).unwrap();
    assert_eq!(made + counting::allocations(|| rig.mix.process(&mut out)), 0);
}
