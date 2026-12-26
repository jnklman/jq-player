//! Bit depth and sample rate of a Lo-Fi, measured (`--nocapture` prints it).

use super::*;

fn grit(bit_depth: f32, sample_rate: f32) -> EffectSettings {
    lofi([0.0; 3], bit_depth, sample_rate)
}

fn sine(rate: u32, freq: f64, peak: f64, seconds: usize) -> Vec<Frame> {
    let sample = |i: usize| ((TAU * freq * i as f64 / f64::from(rate)).sin() * peak) as f32;
    (0..seconds * rate as usize).map(|i| [sample(i); 2]).collect()
}

/// The peak of the part at `freq` (dB), which is taken out.
fn take_part(heard: &mut [Frame], rate: u32, freq: f64) -> f64 {
    let turn = TAU * freq / f64::from(rate);
    let (re, im) = heard.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, frame)| {
        let (sin, cos) = (turn * i as f64).sin_cos();
        (re + f64::from(frame[0]) * cos, im + f64::from(frame[0]) * sin)
    });
    let (re, im) = (re * 2.0 / heard.len() as f64, im * 2.0 / heard.len() as f64);
    for (i, frame) in heard.iter_mut().enumerate() {
        let (sin, cos) = (turn * i as f64).sin_cos();
        *frame = [frame[0] - (re * cos + im * sin) as f32; 2];
    }
    db(f64::hypot(re, im))
}

#[test]
fn all_bits_and_samples_change_no_bit() {
    let input = noise(9000);
    let mut chain = chain(HZ, &[grit(FULL_BIT_DEPTH, FULL_SAMPLE_RATE)]);
    assert_eq!(through(&mut chain, input.clone()), input);
    assert!(!chain.rings());
    // Nor once they were fewer.
    for (bits, rate) in [(5.0, 6000.0), (FULL_BIT_DEPTH, FULL_SAMPLE_RATE)] {
        let (params, parts) = (effect(0, grit(bits, rate)), EffectParts::ALL);
        let change = EffectChange::Set { params, parts, frames: 960, curve: Curve::LINEAR, fade: false };
        chain.change(params.id, change);
        assert!(through(&mut chain, input.clone()) != input);
    }
    assert_eq!(through(&mut chain, input.clone()), input);
}

/// Their grit goes with the sound, and what is quieter than all of them is left alone.
#[test]
fn the_steps_go_with_the_level() {
    for (bits, want) in [(3.0, -7.0), (4.0, -13.5), (6.0, -26.0), (8.0, -38.0), (12.0, -62.0)] {
        let added = |peak_db: f32| {
            let peak = 10f32.powf(peak_db / 20.0);
            let input: Vec<_> = noise(20_000).iter().map(|frame| [frame[0] * peak; 2]).collect();
            let mut heard = through(&mut chain(HZ, &[grit(bits, FULL_SAMPLE_RATE)]), input.clone());
            let level = rms(&heard) / rms(&input);
            heard.iter_mut().zip(&input).for_each(|(frame, own)| *frame = [frame[0] - own[0]; 2]);
            (db(rms(&heard) / rms(&input)), db(level))
        };
        let levels = [0.0, -6.0, -12.0, -20.0, -30.0].map(added);
        println!(
            "{bits} bits: added {:.1?} dB, louder by {:.1?} dB",
            levels.map(|of| of.0),
            levels.map(|of| of.1)
        );
        assert!(levels.iter().all(|(added, louder)| (added - want).abs() < 4.0 && *louder < 2.5));
        let first = 0.5 * (2f32.powf(8.0 / (bits - 1.0).exp2()) - 1.0) / 255.0;
        let quiet: Vec<_> =
            noise(5000).iter().map(|frame| frame.map(|sample| sample * first * 0.99)).collect();
        assert_eq!(through(&mut chain(HZ, &[grit(bits, FULL_SAMPLE_RATE)]), quiet.clone()), quiet);
    }
}

/// At a sample rate that divides that of the device, each sample is held for as many frames.
#[test]
fn a_sample_is_held_until_the_next() {
    let heard = through(&mut chain(HZ, &[grit(8.0, 8000.0)]), noise(6000));
    let steps = heard.windows(2).enumerate();
    let mut every = [0f32; 6];
    for (i, pair) in steps {
        every[i % 6] = every[i % 6].max((pair[0][0] - pair[1][0]).abs());
    }
    // (By rounding a trace of a step may come one frame early or late.)
    every.sort_by(f32::total_cmp);
    assert!(every[5] > 0.1 && every[4] < 1e-6, "{every:?}");
}

/// Beside the images of the held samples there is hardly anything, also where the rates do not divide each other: no
/// beating, and nothing that was too high for the rate comes back below.
#[test]
fn held_samples_do_not_tremble() {
    let mut worst = [f64::MIN; 2];
    for rate in [44_100, 48_000, 96_000] {
        for (own, freq) in [(8000, 997), (8000, 3001), (11_025, 3001), (24_000, 3001), (32_000, 9001)] {
            let input = sine(rate, f64::from(freq), 0.25, 2);
            let settings = grit(FULL_BIT_DEPTH, own as f32);
            let mut heard = through(&mut chain(rate, &[settings]), input).split_off(rate as usize);
            let level = take_part(&mut heard, rate, freq.into());
            let mut images = Vec::new();
            for turn in 1..=rate / own {
                for image in [turn * own - freq, turn * own + freq] {
                    if image < rate / 2 {
                        images.push(take_part(&mut heard, rate, image.into()) - level);
                    }
                }
            }
            let all = db(rms(&heard) * 2f64.sqrt()) - level;
            let low = eq(&[band(BandShape::HighCut(8), own as f32 * 0.4, 0.0, 0.7)]);
            let low = through(&mut chain(rate, &[low]), heard).split_off(rate as usize / 2);
            let rest = db(rms(&low) * 2f64.sqrt()) - level;
            println!(
                "{freq} Hz at {own} Hz on {rate}: {:.1} dB, images {images:.0?} dB, the rest {all:.0} dB, \
                 where the sound is {rest:.0} dB",
                level - db(0.25)
            );
            worst[usize::from(own > 24_000)] = worst[usize::from(own > 24_000)].max(rest);
        }
        // Too high for the rate: cut, not folded back.
        for (own, freq) in [(8000, 5000), (8000, 6500), (24_000, 17_000)] {
            let input = sine(rate, f64::from(freq), 0.25, 2);
            let mut heard = through(&mut chain(rate, &[grit(FULL_BIT_DEPTH, own as f32)]), input)
                .split_off(rate as usize);
            let folded = take_part(&mut heard, rate, f64::from(own - freq)) - db(0.25);
            println!("{freq} Hz at {own} Hz on {rate}: folded back at {folded:.0} dB");
            assert!(folded < -18.0);
        }
    }
    println!("worst rest {worst:.0?} dB");
    // (What is held 32000 times a second has its images where a device of 48000 folds them back, far weaker.)
    assert!(worst[0] < -40.0 && worst[1] < -18.0, "{worst:?}");
}

/// It goes to silence with its sound, and the chain comes to rest.
#[test]
fn nothing_is_held_for_ever() {
    for rate in [44_100, 96_000] {
        for (bits, own) in [(3.0, 1000.0), (8.0, 8000.0), (16.0, 39_000.0)] {
            let mut chain = chain(rate, &[grit(bits, own)]);
            let mut input = noise(rate as usize / 2);
            through(&mut chain, input.clone());
            input.fill([0.0; 2]);
            let heard = through(&mut chain, input);
            let last = heard.iter().rposition(|frame| loudest(&[*frame]) > 3.2e-5).unwrap_or(0);
            let seconds = last as f64 / f64::from(rate);
            println!("{bits} bits at {own} Hz on {rate}: silent after {:.1} ms", seconds * 1000.0);
            assert!(seconds < 0.03 && !chain.rings());
            assert_eq!(heard.last(), Some(&[0.0; 2]));
        }
    }
}

/// Values on their way are heard as steps of the sound itself, never as a click, and its level stays.
#[test]
fn bits_and_samples_glide() {
    let from = grit(FULL_BIT_DEPTH, FULL_SAMPLE_RATE);
    for to in [grit(8.0, 8000.0), grit(FULL_BIT_DEPTH, 8000.0), grit(4.0, FULL_SAMPLE_RATE)] {
        for (from, to) in [(from, to), (to, from)] {
            for frames in [960, 48_000] {
                let mut chain = chain(HZ, &[from]);
                let input = sine(HZ, 300.0, 0.3, 1);
                through(&mut chain, input.clone());
                let (params, parts) = (effect(0, to), EffectParts::ALL);
                let change = EffectChange::Set { params, parts, frames, curve: Curve::LINEAR, fade: true };
                chain.change(params.id, change);
                let heard = through(&mut chain, input.repeat(2));
                let step = heard.windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs()).fold(0.0, f32::max);
                let calm = [from, to].map(|settings| {
                    let heard = through(&mut super::chain(HZ, &[settings]), input.clone());
                    heard.windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs()).fold(0.0, f32::max)
                });
                let quietest = heard
                    .windows(480)
                    .step_by(48)
                    .map(|part| db(rms(part) / rms(&input)))
                    .fold(0.0, f64::min);
                println!("{frames}: step {step:.3}, else {calm:.3?}, dip {quietest:.1} dB");
                assert!(step < calm[0].max(calm[1]) * 1.4 && quietest > -1.0);
            }
        }
    }
}
