//! Drive, noise and crackle, measured (`--nocapture` prints it).

use super::room::spectrum;
use super::*;

/// With all bits and samples.
fn lofi(shares: [f32; 3]) -> EffectSettings {
    super::lofi(shares, FULL_BIT_DEPTH, FULL_SAMPLE_RATE)
}

/// A second of a sine whose frequency is a whole number of Hz, at that peak.
fn sine(freq: f64, peak: f64, seconds: usize) -> Vec<Frame> {
    let sample = |i: usize| ((TAU * freq * i as f64 / f64::from(HZ)).sin() * peak) as f32;
    (0..seconds * HZ as usize).map(|i| [sample(i); 2]).collect()
}

fn part_db(heard: &[Frame], freq: f64) -> f64 {
    let turn = TAU * freq / f64::from(HZ);
    let (re, im) = heard.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, frame)| {
        let (sin, cos) = (turn * i as f64).sin_cos();
        (re + f64::from(frame[0]) * cos, im + f64::from(frame[0]) * sin)
    });
    db(f64::hypot(re, im) * 2.0 / heard.len() as f64)
}

/// The last second of what becomes of a sine.
fn driven(drive: f32, freq: f64, peak: f64) -> Vec<Frame> {
    through(&mut chain(HZ, &[lofi([drive, 0.0, 0.0])]), sine(freq, peak, 2)).split_off(HZ as usize)
}

#[test]
fn nothing_set_changes_no_bit() {
    let input = noise(9000);
    let mut chain = chain(HZ, &[lofi([0.0; 3])]);
    assert_eq!(through(&mut chain, input.clone()), input);
    assert!(!chain.rings());
    // Nor once a drive has gone back to nothing.
    for drive in [0.8, 0.0] {
        let params = effect(0, lofi([drive, 0.0, 0.0]));
        let parts = EffectParts::ALL;
        let change = EffectChange::Set { params, parts, frames: 960, curve: Curve::LINEAR, fade: false };
        chain.change(params.id, change);
        assert!(through(&mut chain, input.clone()) != input);
    }
    through(&mut chain, vec![[0.0; 2]; 40_000]);
    assert_eq!(through(&mut chain, input.clone()), input);
}

/// Speech and music have a peak of about −8 to −14 dBFS where they are as loud as usual.
#[test]
fn the_drive_bends_and_keeps_the_level() {
    for drive in [0.1, 0.25, 0.5, 0.75, 1.0] {
        let own = driven(drive, 200.0, 0.2);
        let part = |of: u32| part_db(&own, f64::from(200 * of)) - part_db(&own, 200.0);
        let middle = own.iter().map(|frame| f64::from(frame[0])).sum::<f64>() / own.len() as f64;
        let gain = |peak: f64| db(rms(&driven(drive, 200.0, peak)) / rms(&sine(200.0, peak, 1)));
        let gains = [0.05, 0.1, 0.2, 0.4, 0.8].map(gain);
        println!(
            "drive {drive}: harmonics 2 to 5 {:.0?} dB, DC {:.1e}, gain at -26, -20, -14, -8, -2 dBFS {gains:.1?} dB",
            [2, 3, 4, 5].map(part),
            middle.abs()
        );
        assert!(middle.abs() < 1e-4, "no DC: {middle}");
        assert!(gains[2].abs() < 2.5 && gains[1] < 8.0 && gains[3] > -5.0, "{gains:?}");
        assert!(part(2).max(part(3)) > [-35.0, -18.0][usize::from(drive >= 0.5)]);
    }
}

/// What is folded back from above half the sample rate stays far below what an equalizer behind it lets through.
#[test]
fn hardly_anything_is_folded_back() {
    let mut worst = f64::MIN;
    for (freq, drive) in
        [997.0, 3001.0, 7001.0].into_iter().flat_map(|freq| [0.25, 0.5, 1.0].map(|d| (freq, d)))
    {
        let mut heard = driven(drive, freq, 0.35);
        let own = part_db(&heard, freq);
        for part in (1..).map(|i| f64::from(i) * freq).take_while(|part| *part < f64::from(HZ / 2)) {
            // (Taken out one by one: over a whole second each stands for itself.)
            let turn = TAU * part / f64::from(HZ);
            let (re, im) = heard.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, frame)| {
                let (sin, cos) = (turn * i as f64).sin_cos();
                (re + f64::from(frame[0]) * cos, im + f64::from(frame[0]) * sin)
            });
            let (re, im) = (re * 2.0 / heard.len() as f64, im * 2.0 / heard.len() as f64);
            for (i, frame) in heard.iter_mut().enumerate() {
                let (sin, cos) = (turn * i as f64).sin_cos();
                *frame = [frame[0] - (re * cos + im * sin) as f32; 2];
            }
        }
        let all = db(rms(&heard) * 2f64.sqrt()) - own;
        let low = eq(&[band(BandShape::HighCut(8), 3000.0, 0.0, 0.7)]);
        let narrowed = through(&mut chain(HZ, &[low]), heard).split_off(9600);
        let low = db(rms(&narrowed) * 2f64.sqrt()) - own;
        println!("{freq} Hz, drive {drive}: folded back {all:.0} dB, below 3 kHz {low:.0} dB");
        worst = worst.max(low);
    }
    assert!(worst < -38.0, "{worst}");
}

/// Noise and crackle alone, of a silent source.
fn alone(rate: u32, id: u64, settings: EffectSettings, seconds: usize) -> Vec<Frame> {
    let mut chain = Chain::new([effect(id, settings)], rate);
    let mut heard = vec![[0.0; 2]; rate as usize * seconds];
    heard.chunks_mut(256).for_each(|block| chain.run_source(block, block.len(), KeyAt::NONE));
    heard
}

#[test]
fn the_noise_has_its_level_and_falls_by_3_db_per_octave() {
    for rate in [44_100, 48_000, 96_000] {
        for (noise, want) in [(0.25, -105.2), (0.5, -93.6), (0.75, -64.7), (1.0, -40.0)] {
            let heard = alone(rate, 1, lofi([0.0, noise, 0.0]), 4);
            let level = db(rms(&heard));
            println!("noise {noise} at {rate} Hz: {level:.1} dBFS");
            assert!((level - want).abs() < 0.7, "{rate}, {noise}: {level}, not {want}");
        }
    }
    let heard = alone(HZ, 1, lofi([0.0, 1.0, 0.0]), 12);
    assert!(heard.iter().all(|[left, right]| left == right), "a single speaker");
    let mut powers = [0.0; 8];
    for part in heard.as_chunks::<{ 1 << 13 }>().0 {
        let part: Vec<_> = part.iter().map(|frame| f64::from(frame[0])).collect();
        let bins = spectrum(&part);
        for (octave, power) in powers.iter_mut().enumerate() {
            let first = 16 << octave;
            *power += bins[first..first * 2].iter().map(|[re, im]| re * re + im * im).sum::<f64>();
        }
    }
    // As loud in each octave from 190 Hz up, as pink noise is.
    let levels = powers.map(|power| 10.0 * power.log10());
    println!("noise by octave from 94 Hz: {:.1?} dB", levels.map(|level| level - levels[3]));
    assert!(levels[1..].iter().all(|level| (level - levels[3]).abs() < 2.0), "{levels:?}");
}

#[test]
fn the_crackle_comes_at_random_and_as_often_as_it_should() {
    for (crackle, all, top) in [(0.25, 21.0, -64.4), (0.5, 85.0, -56.4), (1.0, 340.0, -21.7)] {
        let heard = alone(HZ, 1, lofi([0.0, 0.0, crackle]), 60);
        // A click sets off with a jump: those down to a tenth of the loudest, which are one in eleven.
        let (step, want) = (0.1 * 10f32.powf(top / 20.0), all / 11.0);
        let jumps: Vec<_> = heard
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| (pair[1][0] - pair[0][0]).abs() > step)
            .map(|(i, _)| i)
            .collect();
        let clicks = 1 + jumps.windows(2).filter(|pair| pair[1] - pair[0] > 60).count();
        let (often, peak) = (clicks as f64 / 60.0, db(loudest(&heard).into()));
        let middle = heard.iter().map(|frame| f64::from(frame[0])).sum::<f64>() / heard.len() as f64;
        println!("crackle {crackle}: {often:.1} clicks per second, the loudest {peak:.1} dBFS");
        assert!((often / want - 1.0).abs() < 0.25, "{crackle}: {often}, not {want}");
        assert!((f64::from(top) - 6.0..f64::from(top) + 3.0).contains(&peak), "{peak}");
        assert!(middle.abs() < 1e-5, "{middle}");
    }
}

/// The same each time, in blocks of any length, and another one for another effect.
#[test]
fn the_noise_goes_by_its_seed() {
    let all = lofi([0.5, 0.5, 1.0]);
    let heard = alone(HZ, 1, all, 1);
    assert_eq!(heard, alone(HZ, 1, all, 1));
    let mut chain = Chain::new([effect(1, all)], HZ);
    let mut parts = vec![[0.0; 2]; HZ as usize];
    parts.chunks_mut(77).for_each(|block| chain.run_source(block, block.len(), KeyAt::NONE));
    assert_eq!(heard, parts);
    let other = alone(HZ, 2, all, 1);
    let alike: f64 = heard.iter().zip(&other).map(|(one, other)| f64::from(one[0] * other[0])).sum();
    let power: f64 = heard.iter().map(|frame| f64::from(frame[0]).powi(2)).sum();
    assert!(alike.abs() < 0.1 * power, "{alike} of {power}");
}
