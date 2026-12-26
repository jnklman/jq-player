//! The effects by themselves, run through a chain as voices and busses do.

use std::f64::consts::TAU;

use super::delay::Delay;
use super::*;
use crate::bus::Frame;
use crate::ramp::Curve;

mod gate;
mod grit;
mod lofi;
mod room;
mod stereo;

const HZ: u32 = 48_000;

fn effect(id: u64, settings: EffectSettings) -> EffectParams {
    EffectParams { id: EffectId(id), on: true, settings }
}

fn eq(bands: &[Band]) -> EffectSettings {
    EffectKind::Eq(std::array::from_fn(|i| bands.get(i).copied())).into()
}

fn band(shape: BandShape, freq: f32, gain_db: f32, q: f32) -> Band {
    Band { shape, freq, gain_db, q }
}

fn delay(time: f32, feedback: f32, ping_pong: bool, (dry, wet): (f32, f32)) -> EffectSettings {
    EffectKind::Delay { time, feedback, high_cut: 20_000.0, ping_pong }.mixed(dry, wet)
}

/// One that is `damping` duller, half as large as can be.
fn reverb(decay: f32, pre_delay: f32, damping: f32, (dry, wet): (f32, f32)) -> EffectSettings {
    room([decay, pre_delay, 0.5, damping], [20.0, 20_000.0]).mixed(dry, wet)
}

fn room([decay, pre_delay, size, damping]: [f32; 4], [low_cut, high_cut]: [f32; 2]) -> EffectKind {
    EffectKind::Reverb { decay, pre_delay, size, damping, low_cut, high_cut }
}

fn compressor(threshold_db: f32, ratio: f32, gain_db: f32) -> EffectSettings {
    compressor_hearing(DetectorSettings::WHOLE, threshold_db, ratio, gain_db)
}

fn compressor_hearing(
    detector: DetectorSettings,
    threshold_db: f32,
    ratio: f32,
    gain_db: f32,
) -> EffectSettings {
    let (knee_db, attack, release) = (6.0, 0.001, 0.05);
    EffectKind::Compressor { threshold_db, ratio, knee_db, attack, release, gain_db, detector }.into()
}

fn lofi([drive, noise, crackle]: [f32; 3], bit_depth: f32, sample_rate: f32) -> EffectSettings {
    EffectKind::Lofi { drive, bit_depth, sample_rate, noise, crackle }.into()
}

fn chain(rate: u32, settings: &[EffectSettings]) -> Chain {
    let effects: Vec<_> = settings.iter().enumerate().map(|(i, &s)| effect(i as u64, s)).collect();
    Chain::new(effects, rate)
}

/// `input` through `chain`, in blocks of 256.
fn through(chain: &mut Chain, mut input: Vec<Frame>) -> Vec<Frame> {
    input.chunks_mut(256).for_each(|block| chain.run(block, KeyAt::NONE));
    input
}

fn impulse(frames: usize) -> Vec<Frame> {
    let mut input = vec![[0.0; 2]; frames];
    input[0] = [1.0; 2];
    input
}

/// White noise between −1 and 1, both sides apart.
fn noise(frames: usize) -> Vec<Frame> {
    let mut seed = 1u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    (0..frames).map(|_| [next(), next()]).collect()
}

fn db(gain: f64) -> f64 {
    20.0 * gain.log10()
}

fn rms(frames: &[Frame]) -> f64 {
    let sum: f64 = frames.as_flattened().iter().map(|&s| f64::from(s).powi(2)).sum();
    (sum / (frames.len() * 2) as f64).sqrt()
}

fn loudest(frames: &[Frame]) -> f32 {
    frames.as_flattened().iter().fold(0.0, |peak, s| s.abs().max(peak))
}

/// Level in dB of the left side at `freq`, from the answer to an impulse.
fn response(settings: EffectSettings, freq: f64) -> f64 {
    let heard = through(&mut chain(HZ, &[settings]), impulse(HZ as usize));
    let (mut re, mut im) = (0.0, 0.0);
    for (i, frame) in heard.iter().enumerate() {
        let (sin, cos) = (TAU * freq * i as f64 / f64::from(HZ)).sin_cos();
        re += f64::from(frame[0]) * cos;
        im += f64::from(frame[0]) * sin;
    }
    db(re.hypot(im))
}

#[test]
fn each_shape_of_the_equalizer_has_its_response() {
    use BandShape::*;
    let flat_q = std::f32::consts::FRAC_1_SQRT_2;
    let butterworth = |ratio: f64| -10.0 * (1.0 + ratio.powi(4)).log10();
    let cases = [
        (band(Bell, 1000.0, 12.0, 1.0), vec![(1000.0, 12.0), (30.0, 0.0), (20_000.0, 0.0)]),
        (band(Bell, 1000.0, -12.0, 1.0), vec![(1000.0, -12.0), (30.0, 0.0), (20_000.0, 0.0)]),
        (band(LowShelf, 500.0, 6.0, flat_q), vec![(20.0, 6.0), (500.0, 3.0), (15_000.0, 0.0)]),
        (band(HighShelf, 500.0, -6.0, flat_q), vec![(20.0, 0.0), (500.0, -3.0), (15_000.0, -6.0)]),
        // (Their gain does not count.)
        (
            band(LowCut(2), 500.0, 9.0, flat_q),
            vec![
                (500.0, butterworth(1.0)),
                (250.0, butterworth(2.0)),
                (125.0, butterworth(4.0)),
                (9000.0, 0.0),
            ],
        ),
        (
            band(HighCut(2), 500.0, 9.0, flat_q),
            vec![
                (500.0, butterworth(1.0)),
                (1000.0, butterworth(2.0)),
                (2000.0, butterworth(4.0)),
                (30.0, 0.0),
            ],
        ),
        (band(LowCut(2), 500.0, 0.0, 4.0), vec![(500.0, db(4.0))]),
        // Its width at −3 dB is the frequency by the Q.
        (band(Notch, 1000.0, 9.0, 1.0), vec![(618.0, -3.01), (1618.0, -3.01), (20.0, 0.0), (20_000.0, 0.0)]),
    ];
    for (band, points) in cases {
        for (freq, want) in points {
            let got = response(eq(&[band]), freq);
            assert!((got - want).abs() < 0.25, "{band:?} at {freq} Hz: {got}, not {want}");
        }
    }
    // Whatever their order, cuts are as loud at their corner, and one octave on they are as flat as can be.
    for order in 1..=MAX_ORDER {
        let falls = |octaves: i32| -10.0 * (1.0 + 2f64.powi(2 * order as i32 * octaves)).log10();
        for (shape, on) in [(LowCut(order), 0.5), (HighCut(order), 2.0)] {
            for octaves in [-3, -1, 0, 1, 2] {
                let got = response(eq(&[band(shape, 500.0, 0.0, flat_q)]), 500.0 * f64::powi(on, octaves));
                let near = 0.05 + 0.05 * f64::from(order);
                assert!((got - falls(octaves)).abs() < near, "{shape:?}, {octaves} octaves on: {got}");
            }
            let at_corner = response(eq(&[band(shape, 500.0, 0.0, 4.0)]), 500.0);
            let want = if order == 1 { falls(0) } else { db(4.0) };
            assert!((at_corner - want).abs() < 0.05, "{shape:?}: {at_corner}");
        }
    }
    assert!(response(eq(&[band(Notch, 1000.0, 0.0, 4.0)]), 1000.0) < -80.0);
    let both = eq(&[band(Bell, 1000.0, 5.0, 2.0), band(Bell, 1000.0, 4.0, 2.0)]);
    assert!((response(both, 1000.0) - 9.0).abs() < 0.05, "bands add up");
}

#[test]
fn what_is_off_or_flat_changes_no_bit() {
    use BandShape::*;
    let input = noise(5000);
    let flat = eq(&[Bell, LowShelf, HighShelf].map(|shape| band(shape, 700.0, 0.0, 1.3)));
    assert_eq!(through(&mut chain(HZ, &[flat, eq(&[])]), input.clone()), input);
    let all = [
        eq(&[band(Bell, 700.0, 9.0, 1.0)]),
        delay(0.02, 0.5, true, (1.0, 1.0)),
        reverb(2.0, 0.0, 0.4, (1.0, 1.0)),
        compressor(-30.0, 8.0, 6.0),
        lofi([0.8, 0.5, 0.5], 6.0, 9000.0),
        EffectKind::Limiter { ceiling_db: -12.0, release: 0.1 }.into(),
    ];
    let off: Vec<_> =
        all.iter().enumerate().map(|(i, &s)| EffectParams { on: false, ..effect(i as u64, s) }).collect();
    let mut chain = Chain::new(off, HZ);
    assert_eq!(through(&mut chain, input.clone()), input);
    assert!(!chain.rings());
}

/// Of every kind but the limiter: without the signal itself it is the effect alone, bit for bit, and else the sum of both.
#[test]
fn the_signal_and_the_effect_have_levels_of_their_own() {
    let input = noise(5000);
    for own in [
        eq(&[band(BandShape::LowCut(3), 700.0, 0.0, 1.0)]),
        delay(0.02, 0.5, true, (0.0, 1.0)),
        reverb(2.0, 0.0, 0.4, (0.0, 1.0)),
        compressor(-30.0, 8.0, 6.0),
        lofi([0.6, 0.5, 0.5], 6.0, 9000.0),
    ] {
        let heard = |dry, wet| through(&mut chain(HZ, &[own.kind.mixed(dry, wet)]), input.clone());
        assert_eq!(own, own.kind.into());
        let effect = heard(0.0, 1.0);
        assert!(effect != input);
        assert_eq!(heard(1.0, 0.0), input);
        for (dry, wet) in [(1.0, 1.0), (0.3, 0.6), (0.0, 0.5), (0.0, 0.0)] {
            for ((got, input), effect) in heard(dry, wet).iter().zip(&input).zip(&effect) {
                let want = [0, 1].map(|side| input[side] * dry + effect[side] * wet);
                assert_eq!(*got, want, "{own:?} {dry} {wet}");
            }
        }
    }
}

/// Beside the signal itself its ceiling would not hold: whatever is asked for, there is only the limited signal.
#[test]
fn a_limiter_has_no_levels() {
    let kind = EffectKind::Limiter { ceiling_db: -12.0, release: 0.1 };
    let heard = |settings| through(&mut chain(HZ, &[settings]), noise(5000));
    let limited = heard(kind.into());
    for (dry, wet) in [(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (0.4, 0.7)] {
        assert_eq!(heard(kind.mixed(dry, wet)), limited, "{dry} {wet}");
    }
    let mut chain = chain(HZ, &[kind.into()]);
    for part in [EffectPart::Dry, EffectPart::Wet] {
        chain.change(EffectId(0), EffectChange::Put { part, ramp: crate::ramp::Ramp::constant(0.5) });
    }
    assert_eq!(through(&mut chain, noise(5000)), limited);
}

/// The frames that are not silent, with their left and right.
fn sounding(frames: &[Frame]) -> Vec<(usize, f32, f32)> {
    let round = |s: f32| (s * 1000.0).round() / 1000.0;
    let loud = frames.iter().enumerate().filter(|(_, frame)| frame.iter().any(|s| s.abs() > 5e-4));
    loud.map(|(i, &[l, r])| (i, round(l), round(r))).collect()
}

#[test]
fn echoes_come_at_their_frame() {
    // So little treble is lost at 1 kHz that each echo stays one frame.
    let echoes = |settings, input: Vec<Frame>| sounding(&through(&mut chain(1000, &[settings]), input));
    let left = || {
        let mut input = vec![[0.0; 2]; 400];
        input[0] = [1.0, 0.0];
        input
    };
    let straight = echoes(delay(0.1, 0.5, false, (1.0, 1.0)), left());
    assert_eq!(straight, [(0, 1.0, 0.0), (100, 1.0, 0.0), (200, 0.5, 0.0), (300, 0.25, 0.0)]);
    let wet = echoes(delay(0.1, 0.0, false, (0.0, 1.0)), left());
    assert_eq!(wet, [(100, 1.0, 0.0)]);
    let some = echoes(delay(0.1, 0.0, false, (1.0, 0.5)), left());
    assert_eq!(some, [(0, 1.0, 0.0), (100, 0.5, 0.0)]);
    // The middle of the signal begins on the left.
    let crossing = echoes(delay(0.1, 0.5, true, (0.0, 1.0)), impulse(400));
    assert_eq!(crossing, [(100, 1.0, 0.0), (200, 0.0, 0.5), (300, 0.25, 0.0)]);
}

#[test]
fn echoes_lose_their_treble_above_the_tone() {
    let settings = EffectKind::Delay { time: 0.1, feedback: 0.9, high_cut: 1000.0, ping_pong: false }.into();
    let input: Vec<Frame> = (0..HZ as usize / 2)
        .map(
            |i| if i < 2400 { [(TAU * 6000.0 * i as f64 / f64::from(HZ)).sin() as f32; 2] } else { [0.0; 2] },
        )
        .collect();
    let heard = through(&mut chain(HZ, &[settings]), input);
    let echo = |number: usize| rms(&heard[number * 4800 + 600..][..1200]);
    assert!((db(echo(1)) + 3.0).abs() < 0.1, "the first one is as it was");
    let lost = db(echo(2) / echo(1));
    assert!((-19.0..-13.0).contains(&lost), "{lost}");
}

/// Time to −60 dB of what a reverb leaves below 1 kHz of an impulse, from its fall between 20 % and 60 % of `decay`.
fn decay_time(rate: u32, decay: f32) -> f64 {
    let cut = eq(&[band(BandShape::HighCut(2), 1000.0, 0.0, 0.7)]);
    let mut chain = chain(rate, &[reverb(decay, 0.0, 0.0, (0.0, 1.0)), cut]);
    let heard = through(&mut chain, impulse((decay * rate as f32 * 0.8) as usize));
    let window = (decay * 0.1 * rate as f32) as usize;
    let at = |share: f32| db(rms(&heard[(share * decay * rate as f32) as usize..][..window]));
    0.4 * f64::from(decay) * 60.0 / (at(0.2) - at(0.6))
}

#[test]
fn a_reverb_dies_away_in_its_time() {
    for rate in [44_100, 48_000, 96_000, 192_000] {
        for decay in [0.5, 2.0] {
            let got = decay_time(rate, decay);
            assert!((got / f64::from(decay) - 1.0).abs() < 0.15, "{decay} s at {rate} Hz: {got}");
        }
    }
    let got = decay_time(HZ, 8.0);
    assert!((got / 8.0 - 1.0).abs() < 0.1, "{got}");
}

#[test]
fn a_reverb_is_about_as_loud_as_what_it_hears() {
    // (Without treble and bass, which it loses on the way.)
    let cut = eq(&[band(BandShape::HighCut(2), 1000.0, 0.0, 0.7)]);
    for decay in [0.2, 0.5, 2.0, 8.0] {
        let input = through(&mut chain(HZ, &[cut]), noise((HZ as f32 * (decay * 1.5 + 0.5)) as usize));
        let heard = through(&mut chain(HZ, &[reverb(decay, 0.0, 0.0, (0.0, 1.0))]), input.clone());
        let last = heard.len() - HZ as usize / 2;
        let level = db(rms(&heard[last..]) / rms(&input[last..]));
        assert!(level.abs() < 2.0, "{decay} s: {level} dB");
    }
}

/// A room that becomes as dull as it can be keeps nothing of what its lines held then: it stood still in them.
#[test]
fn a_reverb_that_turns_dull_falls_silent() {
    for decay in [0.2, 0.5, 1.0, 2.0] {
        let room = |damping| room([decay, 0.0, 1.0, damping], [20.0, 20_000.0]).into();
        let mut chain = chain(HZ, &[room(0.0)]);
        through(&mut chain, noise(HZ as usize));
        let params = effect(0, room(0.95));
        let change = EffectChange::Set {
            params,
            parts: EffectParts::ALL,
            frames: 960,
            curve: Curve::LINEAR,
            fade: false,
        };
        chain.change(EffectId(0), change);
        let rest = through(&mut chain, vec![[0.0; 2]; 3 * HZ as usize]);
        assert!(loudest(&rest[2 * HZ as usize..]) < 1e-5, "{decay} s: {:?}", rest[2 * HZ as usize]);
    }
}

#[test]
fn a_reverb_waits_for_its_pre_delay() {
    let first = |pre_delay| {
        let heard =
            through(&mut chain(HZ, &[reverb(1.0, pre_delay, 0.0, (0.0, 1.0))]), impulse(HZ as usize / 2));
        heard.iter().position(|frame| frame[0] != 0.0).unwrap()
    };
    assert_eq!(first(0.1) - first(0.0), 4800);
}

#[test]
fn nothing_grows_without_end_at_the_limits() {
    let wild = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, 1e9];
    for rate in [44_100, 48_000, 96_000, 192_000] {
        let mut all = vec![
            reverb(12.0, 0.2, 0.0, (0.0, 1.0)),
            reverb(12.0, 0.0, 0.95, (0.0, 1.0)),
            reverb(0.2, 0.2, 0.95, (1.0, 1.0)),
            delay(0.01, 0.95, true, (0.0, 1.0)),
            delay(4.0, 0.95, false, (0.0, 1.0)),
        ];
        for shape in
            [1, 2, 8, 0, u32::MAX].into_iter().flat_map(|n| [BandShape::LowCut(n), BandShape::HighCut(n)])
        {
            for freq in [20.0, 20_000.0] {
                all.extend([0.1, 10.0].map(|q| eq(&[band(shape, freq, 0.0, q)])));
            }
        }
        for shape in [BandShape::LowShelf, BandShape::Bell, BandShape::Notch, BandShape::HighShelf] {
            for freq in [20.0, 20_000.0] {
                all.extend([0.1, 10.0].map(|q| eq(&[band(shape, freq, 18.0, q)])));
            }
        }
        all.extend(wild.map(|x| eq(&[band(BandShape::Bell, x, x, x)])));
        all.extend(wild.map(|x| delay(x, x, true, (x, x))));
        all.extend(wild.map(|x| room([x; 4], [x; 2]).mixed(x, x)));
        all.extend(wild.map(|x| {
            let compressor = EffectKind::Compressor {
                threshold_db: x,
                ratio: x,
                knee_db: x,
                attack: x,
                release: x,
                gain_db: x,
                detector: DetectorSettings { low_cut: x, high_cut: x, key: Key::Own },
            };
            compressor.mixed(x, x)
        }));
        all.extend(wild.map(|x| {
            let gate = EffectKind::Gate {
                mode: GateMode::Gate,
                threshold_db: x,
                range_db: x,
                attack: x,
                hold: x,
                release: x,
                detector: DetectorSettings { low_cut: x, high_cut: x, key: Key::Own },
            };
            gate.mixed(x, x)
        }));
        all.extend(wild.map(|x| {
            let gate = EffectKind::Gate {
                mode: GateMode::Expander(u32::MAX),
                threshold_db: x,
                range_db: x,
                attack: x,
                hold: x,
                release: x,
                detector: DetectorSettings::WHOLE,
            };
            gate.mixed(x, x)
        }));
        all.extend(wild.map(|x| lofi([x; 3], x, x).kind.mixed(x, x)));
        all.extend(wild.map(|x| EffectKind::Limiter { ceiling_db: x, release: x }.mixed(x, x)));
        all.extend(wild.map(|x| {
            let choices = StereoChoices { source: StereoSource::Right, swap: true, invert: [true, false] };
            EffectKind::Stereo { width: x, choices }.mixed(x, x)
        }));
        for settings in all {
            let heard = through(&mut chain(rate, &[settings]), noise(rate as usize / 4));
            let peak = loudest(&heard);
            assert!(peak.is_finite() && peak < 60.0, "{settings:?} at {rate} Hz: {peak}");
        }
    }
}

#[test]
fn what_a_limiter_takes_away_is_a_number_whatever_comes_in() {
    let mut chain = chain(HZ, &[EffectKind::Limiter { ceiling_db: -24.0, release: 1.0 }.into()]);
    through(&mut chain, vec![[1e12; 2]; 64]);
    let reductions: Vec<_> = chain.take_reductions().map(|(_, db)| db).collect();
    assert!(matches!(reductions[..], [db] if (100.0..=120.0).contains(&db)), "{reductions:?}");
}

/// A delay that gets a larger memory again and again sounds as one that had the largest from the start, and copies
/// nothing for it: the audio thread has no time for that.
#[test]
fn a_delay_goes_on_from_memory_to_memory() {
    let rate = 1000.0;
    let values = |time| {
        let high_cut = 20_000.0;
        EffectKind::Delay { time, feedback: 0.7, high_cut, ping_pong: false }.mixed(1.0, 1.0).values()
    };
    let make = |memory: f32| {
        let mut delay = Delay::new(rate, memory);
        delay.aim(&values(0.4), 0);
        delay
    };
    let (mut whole, mut grown) = (make(4.0), make(0.5));
    let run = |whole: &mut Delay, grown: &mut Delay, input: Vec<Frame>| {
        let (mut want, mut got) = (input.clone(), input);
        whole.run(&mut want);
        grown.run(&mut got);
        assert_eq!(got, want);
        got
    };
    // (Less than the first memory holds.) The larger ones quickly one after the other, so that all are needed.
    run(&mut whole, &mut grown, noise(400));
    for (memory, time, frames) in [(1.0, 0.9, 120), (2.0, 1.9, 70), (4.0, 3.9, 9000)] {
        grown.grow(&mut Delay::new(rate, memory));
        [&mut whole, &mut grown].into_iter().for_each(|delay| delay.aim(&values(time), 50));
        run(&mut whole, &mut grown, noise(frames));
    }
    // One that is full has lost what the one before it was next to: that is not heard again.
    let mut grown = make(0.5);
    grown.run(&mut noise(500));
    grown.grow(&mut Delay::new(rate, 1.0));
    grown.run(&mut vec![[0.0; 2]; 20_000]);
    grown.aim(&values(0.9), 0);
    grown.grow(&mut Delay::new(rate, 2.0));
    grown.aim(&values(1.9), 0);
    let mut silence = vec![[0.0; 2]; 2500];
    grown.run(&mut silence);
    assert!(loudest(&silence) < 1e-3, "{}", loudest(&silence));

    let mut grown = make(0.5);
    grown.run(&mut noise(500));
    grown.grow(&mut Delay::new(rate, 1.0));
    grown.clear();
    let mut silence = vec![[0.0; 2]; 3000];
    grown.run(&mut silence);
    assert_eq!(loudest(&silence), 0.0, "nothing of the memory before is left either");
}

#[test]
fn a_number_that_is_none_leaves_no_trace() {
    let mut chain = chain(HZ, &[room([5.0, 0.0, 0.0, 0.4], [20.0, 20_000.0]).into()]);
    let mut input = noise(1024);
    input[300] = [f32::NAN; 2];
    let heard = through(&mut chain, input);
    assert!(heard[256..512].iter().all(|&frame| frame == [0.0; 2]), "silent for a block");
    assert!(loudest(&heard).is_finite() && loudest(&heard[512..]) < 10.0);
    assert!(loudest(&through(&mut chain, noise(9600))) > 0.1, "it goes on");
}

#[test]
fn a_limiter_never_lets_anything_above_its_ceiling() {
    for ceiling_db in [-24.0, -6.0, 0.0] {
        let settings = EffectKind::Limiter { ceiling_db, release: 0.005 }.into();
        let ceiling = crate::db_to_gain(ceiling_db);
        let input: Vec<Frame> = noise(20_000)
            .iter()
            .enumerate()
            .map(|(i, frame)| frame.map(|s| s * if i / 5000 % 2 == 0 { 8.0 } else { 0.01 }))
            .collect();
        let heard = through(&mut chain(HZ, &[settings]), input.clone());
        assert!(loudest(&heard) <= ceiling, "{} above {ceiling}", loudest(&heard));
        assert!(loudest(&heard) > ceiling * 0.99);
        assert_eq!(heard[9900..10_000], input[9900..10_000], "what is below passes once it has let go");
        let image = |frame: &Frame| (frame[0] * 1e3 / frame[1]).round();
        assert_eq!(image(&heard[100]), image(&input[100]), "both sides together");
    }
}

#[test]
fn a_compressor_follows_its_curve() {
    let level = |input_db: f32, settings| {
        let heard = through(&mut chain(HZ, &[settings]), vec![[crate::db_to_gain(input_db); 2]; HZ as usize]);
        db(f64::from(heard[heard.len() - 1][0]))
    };
    // Threshold −20 dB, bent over ±3 dB around it.
    for (input, want) in [(-40.0, -40.0), (-23.0, -23.0), (-20.0, -20.5625), (-10.0, -17.5), (0.0, -15.0)] {
        let got = level(input, compressor(-20.0, 4.0, 0.0));
        assert!((got - want).abs() < 0.02, "{input}: {got}, not {want}");
    }
    let bent = |knee_db| {
        let (threshold_db, ratio, attack, release, gain_db) = (-20.0, 4.0, 0.001, 0.05, 0.0);
        let detector = DetectorSettings::WHOLE;
        EffectKind::Compressor { threshold_db, ratio, knee_db, attack, release, gain_db, detector }.into()
    };
    for (knee_db, input, want) in [
        (0.0, -20.1, -20.1),
        (0.0, -20.0, -20.0),
        (0.0, -19.0, -19.75),
        (24.0, -33.0, -33.0),
        (24.0, -20.0, -22.25),
        (24.0, -8.0, -17.0),
    ] {
        let got = level(input, bent(knee_db));
        assert!((got - want).abs() < 0.02, "a bend of {knee_db}, {input}: {got}, not {want}");
    }
    assert!((level(0.0, compressor(-20.0, 4.0, 6.0)) + 9.0).abs() < 0.02, "its own gain on top");
    assert!((level(-3.0, compressor(-20.0, 1.0, 0.0)) + 3.0).abs() < 1e-3, "1:1 takes nothing away");
}

/// With its detector uncut a compressor is, to the bit, one that goes by the signal itself.
#[test]
fn a_detector_without_cuts_hears_the_signal_itself() {
    let input: Vec<Frame> =
        (0..9000).zip(noise(9000)).map(|(i, f)| f.map(|s| s * (i / 3000) as f32)).collect();
    let heard = through(&mut chain(HZ, &[compressor(-20.0, 4.0, 3.0)]), input.clone());
    let share = |secs: f32| 1.0 - (-1.0 / (secs * HZ as f32)).exp();
    let (attack, release, gain) = (share(0.001), share(0.05), crate::db_to_gain(3.0));
    let (mut down, mut worst) = (0f32, 0f32);
    for (frame, heard) in input.iter().zip(&heard) {
        let over = 20.0 * frame[0].abs().max(frame[1].abs()).max(1e-6).log10() + 20.0;
        let above = if over > 3.0 { over } else { (over + 3.0).max(0.0).powi(2) / 12.0 };
        let wanted = above * 0.75;
        down += if wanted > down { attack } else { release } * (wanted - down);
        let want = frame.map(|sample| sample * (10f32.powf(down / -20.0) * gain));
        worst = worst.max((want[0] - heard[0]).abs());
    }
    assert!(worst < 1e-5, "{worst}");
    // On their way back to the ends of their range the cuts are gone altogether.
    let cut = DetectorSettings { low_cut: 300.0, high_cut: 4000.0, key: Key::Own };
    let mut back = chain(HZ, &[compressor_hearing(cut, -20.0, 4.0, 3.0)]);
    let params = effect(0, compressor(-20.0, 4.0, 3.0));
    let set = |frames| EffectChange::Set {
        params,
        parts: EffectParts::ALL,
        frames,
        curve: Curve::LINEAR,
        fade: false,
    };
    through(&mut back, noise(512));
    back.change(params.id, set(960));
    through(&mut back, vec![[0.0; 2]; 2 * HZ as usize]);
    assert_eq!(through(&mut back, input), heard);
}

/// The cuts of a detector change what it goes by, and nothing of what is heard.
#[test]
fn the_cuts_of_a_detector_are_not_heard() {
    let level = |freq: f64, low_cut: f32, high_cut: f32| {
        let settings =
            compressor_hearing(DetectorSettings { low_cut, high_cut, key: Key::Own }, -30.0, 20.0, 0.0);
        let turn = std::f64::consts::TAU * freq / f64::from(HZ);
        let input: Vec<Frame> = (0..HZ).map(|i| [((f64::from(i) * turn).sin() * 0.5) as f32; 2]).collect();
        let heard = through(&mut chain(HZ, &[settings]), input.clone());
        let last = HZ as usize / 2..;
        db(rms(&heard[last.clone()]) / rms(&input[last]))
    };
    let whole = [60.0, 1000.0, 9000.0].map(|freq| level(freq, 20.0, 20_000.0));
    assert!(whole.iter().all(|db| (-24.0..-18.0).contains(db)), "{whole:?}");
    // 12 dB per octave below 1200 Hz take 52 dB of 60 Hz: far below the threshold.
    assert!(level(60.0, 1200.0, 20_000.0).abs() < 0.01, "a rumble passes as it is");
    assert!((level(9000.0, 1200.0, 20_000.0) - whole[2]).abs() < 0.3);
    assert!(level(9000.0, 20.0, 500.0).abs() < 0.01, "so does what is bright");
    assert!((level(60.0, 20.0, 500.0) - whole[0]).abs() < 0.3);
}

/// Attack and release are the times to 63 % of the way.
#[test]
fn a_compressor_takes_its_time() {
    let settings = EffectKind::Compressor {
        threshold_db: -20.0,
        ratio: 20.0,
        knee_db: 6.0,
        attack: 0.01,
        release: 0.1,
        gain_db: 0.0,
        detector: DetectorSettings::WHOLE,
    }
    .into();
    let input: Vec<Frame> = (0..24_000).map(|i| if i < 12_000 { [1.0; 2] } else { [0.01; 2] }).collect();
    let heard = through(&mut chain(HZ, &[settings]), input);
    let down = |at: usize, input: f64| -db(f64::from(heard[at][0]) / input);
    assert!((down(480, 1.0) - 19.0 * 0.632).abs() < 0.1, "{}", down(480, 1.0));
    assert!((down(12_000 + 4800, 0.01) - 19.0 * 0.368).abs() < 0.1, "{}", down(16_800, 0.01));
}

#[test]
fn a_chain_rings_until_its_tail_is_quiet() {
    let mut chain = chain(1000, &[delay(0.1, 0.5, false, (1.0, 1.0))]);
    chain.run(&mut [[1.0; 2]; 10], KeyAt::NONE);
    assert!(chain.rings());
    let mut frames = 0;
    while chain.rings() {
        chain.run(&mut [[0.0; 2]; 10], KeyAt::NONE);
        frames += 10;
    }
    // −90 dB is reached with the 16th echo.
    assert!((1500..1800).contains(&frames), "{frames}");
}

/// A longer time set while it rings: what is still to come is waited for.
#[test]
fn a_chain_rings_on_when_its_way_gets_longer() {
    let mut chain = chain(1000, &[delay(0.1, 0.0, false, (1.0, 1.0))]);
    chain.run(&mut [[1.0; 2]; 50], KeyAt::NONE);
    chain.run(&mut [[0.0; 2]; 40], KeyAt::NONE);
    let params = effect(0, delay(0.4, 0.0, false, (1.0, 1.0)));
    let parts = EffectParts::ALL;
    chain.change(
        params.id,
        EffectChange::Set { params, parts, frames: 20, curve: Curve::LINEAR, fade: false },
    );
    let heard = through(&mut chain, vec![[0.0; 2]; 256]);
    assert!(loudest(&heard[100..]) == 0.0 && chain.rings());
    assert!(loudest(&through(&mut chain, vec![[0.0; 2]; 256])) == 1.0);
}

/// Every number an effect has can be named, set and read by its part, and only those of its kind.
#[test]
fn each_part_stands_for_one_value() {
    let full = Band { shape: BandShape::Bell, freq: 100.0, gain_db: 1.0, q: 2.0 };
    let kinds = [
        (EffectKind::Eq([Some(full); MAX_BANDS]).into(), 26),
        (delay(0.3, 0.2, true, (1.0, 0.8)), 5),
        (room([2.0, 0.05, 0.5, 0.7], [100.0, 9000.0]).mixed(1.0, 0.8), 8),
        (
            compressor_hearing(
                DetectorSettings { low_cut: 100.0, high_cut: 9000.0, key: Key::Own },
                -20.0,
                3.0,
                2.0,
            ),
            10,
        ),
        (
            EffectKind::Gate {
                mode: GateMode::Expander(3),
                threshold_db: -40.0,
                range_db: -20.0,
                attack: 0.01,
                hold: 0.1,
                release: 0.2,
                detector: DetectorSettings { low_cut: 100.0, high_cut: 9000.0, key: Key::Own },
            }
            .mixed(0.1, 0.8),
            9,
        ),
        (lofi([0.4, 0.3, 0.5], 8.0, 8000.0).kind.mixed(0.3, 0.8), 7),
        (EffectKind::Limiter { ceiling_db: -3.0, release: 0.1 }.into(), 2),
        (EffectKind::Stereo { width: 0.5, choices: StereoChoices::default() }.into(), 1),
    ];
    for (settings, count) in kinds {
        let mut every = EffectParts::ALL;
        let parts: Vec<_> =
            std::iter::from_fn(|| every.pop()).filter_map(|i| Some((i, settings.part_at(i)?))).collect();
        assert_eq!(parts.len(), count + 1);
        for (i, part) in parts {
            assert!(EffectParts::NONE.with(part).has(i));
            let mut other = settings;
            other.set(part, 0.21);
            if part == EffectPart::On {
                assert_eq!(settings, other);
                continue;
            }
            // (Brought into range where it is not.)
            let changes = effect(0, settings).changes(&effect(0, other));
            assert_eq!(changes, EffectParts::NONE.with(part), "{part:?}");
            let scaled = part.scaled(0.21);
            assert!((part.unscaled(scaled) - 0.21).abs() < 1e-6);
            if other.values()[i] == scaled {
                continue;
            }
            assert!(
                matches!(part, EffectPart::BandFreq(_) | EffectPart::Threshold)
                    || matches!(part, EffectPart::LowCut | EffectPart::HighCut)
                    || part == EffectPart::Ceiling
                    || part == EffectPart::Range
                    || part == EffectPart::Ratio
                    || matches!(part, EffectPart::BitDepth | EffectPart::SampleRate)
                    || part == EffectPart::PreDelay,
                "{part:?}"
            );
        }
    }
    let beyond = EffectParts::NONE.with(EffectPart::BandQ(MAX_BANDS));
    assert!(beyond.is_empty() && !beyond.contains(EffectPart::BandQ(MAX_BANDS)));
}

/// What sounds when a chain is fed again in the fade at the end of its longest tail: the new sound as ever, and the old
/// one from there on at the level the fade had. All kinds of memory are lowered alike, also where they are read at two
/// places.
#[test]
fn what_is_left_of_a_tail_is_lowered_and_nothing_else() {
    const RATE: u32 = 8000;
    let (fed_again, rate) = (28 * RATE as usize + 77, RATE as usize);
    let sounds = |first: bool, again: bool| {
        let mut input = vec![[0.0; 2]; 32 * rate];
        let noise = noise(rate);
        if first {
            input[..rate].copy_from_slice(&noise);
        }
        if again {
            input[fed_again..][..rate]
                .iter_mut()
                .zip(&noise)
                .for_each(|(to, [l, r])| *to = [r * 0.3, l * 0.3]);
        }
        input
    };
    let settings = [
        eq(&[band(BandShape::Bell, 90.0, 12.0, 8.0)]),
        delay(1.3, 0.95, true, (1.0, 1.0)),
        room([12.0, 0.1, 0.9, 0.3], [60.0, 3000.0]).mixed(1.0, 1.0),
        lofi([0.0; 3], FULL_BIT_DEPTH, 3000.0),
    ];
    // Without a limit: a source that never ends.
    let endless = |mut input: Vec<Frame>, moves: bool| {
        let mut chain = chain(RATE, &settings);
        play(&mut chain, &mut input, moves, |chain, block| chain.run_source(block, block.len(), KeyAt::NONE));
        input
    };
    fn play(chain: &mut Chain, input: &mut [Frame], moves: bool, run: impl Fn(&mut Chain, &mut [Frame])) {
        for (i, block) in input.chunks_mut(100).enumerate() {
            // Just before it is fed again, so that both are read at two places.
            if moves && i == 2239 {
                let params = effect(1, delay(1.1, 0.95, true, (1.0, 1.0)));
                let change = EffectChange::Set {
                    params,
                    parts: EffectParts::ALL,
                    frames: 20,
                    curve: Curve::LINEAR,
                    fade: false,
                };
                chain.change(params.id, change);
            }
            run(chain, block);
        }
    }
    for moves in [false, true] {
        let (old, new) = (endless(sounds(true, false), moves), endless(sounds(false, true), moves));
        let mut heard = sounds(true, true);
        play(&mut chain(RATE, &settings), &mut heard, moves, |chain, block| chain.run(block, KeyAt::NONE));
        let way = (fed_again - 26 * rate) as f32 / (5 * rate) as f32;
        let level = 1.0 - way * way * (3.0 - 2.0 * way);
        assert!((0.3..0.7).contains(&level) && loudest(&old[fed_again..]) > 0.05);
        for i in 0..heard.len() {
            let limit = if i < 26 * rate { 1.0 } else { level };
            if (26 * rate..fed_again).contains(&i) {
                continue;
            }
            for side in 0..2 {
                let want = old[i][side] * limit + new[i][side];
                assert!((heard[i][side] - want).abs() < 2e-3, "{i}: {}, not {want}", heard[i][side]);
            }
        }
    }
}
