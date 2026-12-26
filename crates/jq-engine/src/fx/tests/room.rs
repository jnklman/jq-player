//! The reverb as a room: measured from its answer to an impulse, with what a hall is measured by.

use super::*;

const RATE: f64 = HZ as f64;

/// What a room makes of an impulse, both sides, without the impulse itself.
struct Answer(Vec<Frame>);

/// `[re, im]` of each bin of `signal`, whose length is a power of two.
pub(super) fn spectrum(signal: &[f64]) -> Vec<[f64; 2]> {
    let count = signal.len();
    let bits = count.trailing_zeros();
    let mut bins: Vec<[f64; 2]> =
        (0..count).map(|i| [signal[i.reverse_bits() >> (usize::BITS - bits)], 0.0]).collect();
    let mut half = 1;
    while half < count {
        for i in 0..half {
            let (sin, cos) = (-TAU * i as f64 / (2 * half) as f64).sin_cos();
            for at in (i..count).step_by(2 * half) {
                let ([a, b], [c, d]) = (bins[at], bins[at + half]);
                let turned = [c * cos - d * sin, c * sin + d * cos];
                bins[at] = [a + turned[0], b + turned[1]];
                bins[at + half] = [a - turned[0], b - turned[1]];
            }
        }
        half *= 2;
    }
    bins
}

impl Answer {
    fn of(settings: EffectSettings, seconds: f64) -> Self {
        Self(through(&mut chain(HZ, &[settings]), impulse((seconds * RATE) as usize)))
    }

    fn side(&self, side: usize) -> impl DoubleEndedIterator<Item = f64> + ExactSizeIterator + Clone {
        self.0.iter().map(move |frame| f64::from(frame[side]))
    }

    /// Seconds until it begins, the later side.
    fn begins(&self) -> f64 {
        let first = |side| self.side(side).position(|s| s.abs() > 1e-6).unwrap();
        first(0).max(first(1)) as f64 / RATE
    }

    /// How dense the echoes are around `at` seconds (Abel and Huang): the share of samples beyond the standard deviation in
    /// 25 ms, against that of noise. 1: no echo can be told from the next any more.
    fn density(&self, at: f64) -> f64 {
        let half = (0.0125 * RATE) as usize;
        let from = ((at * RATE) as usize).saturating_sub(half);
        let one = |side| {
            let part: Vec<f64> = self.side(side).skip(from).take(2 * half).collect();
            let deviation = (part.iter().map(|s| s * s).sum::<f64>() / part.len() as f64).sqrt();
            let beyond = part.iter().filter(|s| s.abs() > deviation).count();
            beyond as f64 / part.len() as f64 / 0.3173
        };
        (one(0) + one(1)) / 2.0
    }

    /// Seconds until the echoes are as dense as `density` for the first time.
    fn dense_after(&self, density: f64) -> f64 {
        (0..400).map(|i| f64::from(i) * 0.005).find(|&at| self.density(at) >= density).unwrap_or(f64::NAN)
    }

    /// Time to −60 dB in the octave around `freq` by the fall from −5 dB on by `range` dB, of what is still to come.
    fn decay(&self, freq: f64, range: f64) -> f64 {
        let edge = std::f64::consts::SQRT_2;
        let cut = |shape, freq: f64| band(shape, freq as f32, 0.0, std::f32::consts::FRAC_1_SQRT_2);
        let octave = eq(&[
            cut(BandShape::LowCut(8), freq / edge),
            cut(BandShape::HighCut(8), (freq * edge).min(20_000.0)),
        ]);
        let mut left: Vec<f64> = through(&mut chain(HZ, &[octave]), self.0.clone())
            .iter()
            .map(|frame| frame.iter().map(|&s| f64::from(s).powi(2)).sum())
            .collect();
        let mut sum = 0.0;
        for energy in left.iter_mut().rev() {
            sum += *energy;
            *energy = sum;
        }
        let at = |db: f64| left.iter().position(|&left| left <= sum * 10f64.powf(db / 10.0)).unwrap() as f64;
        (at(-5.0 - range) - at(-5.0)) / RATE * 60.0 / range
    }

    /// The part from `from` seconds on that is 2^`bits` frames long, with its fall by 60 dB in `decay` seconds taken out
    /// and rounded at both ends.
    fn part(&self, side: usize, from: f64, bits: u32, decay: f64) -> Vec<f64> {
        let count = 1 << bits;
        let grows = 10f64.powf(3.0 / (decay * RATE));
        let hann = |i: usize| 0.5 - 0.5 * (TAU * i as f64 / count as f64).cos();
        let part = self.side(side).skip((from * RATE) as usize).take(count);
        let mut part: Vec<f64> = part.enumerate().map(|(i, s)| s * grows.powi(i as i32) * hann(i)).collect();
        part.resize(count, 0.0);
        part
    }

    /// How far (dB) single frequencies stand out in what rings from `from` seconds on, between 200 Hz and 4 kHz: how much
    /// the bins scatter (5.6 for noise), and the highest above those around it (about 10 for noise).
    fn ring(&self, from: f64, decay: f64) -> (f64, f64) {
        let bins = spectrum(&self.part(0, from, 16, decay));
        let bin = |freq: f64| (freq / RATE * bins.len() as f64) as usize;
        let power: Vec<f64> = bins.iter().map(|[re, im]| re * re + im * im).collect();
        let above: Vec<f64> = (bin(200.0)..bin(4000.0))
            .map(|i| {
                let around = &power[i - i / 8..i + i / 8];
                10.0 * (power[i] * around.len() as f64 / around.iter().sum::<f64>()).log10()
            })
            .collect();
        let mean = above.iter().sum::<f64>() / above.len() as f64;
        let scatter = (above.iter().map(|db| (db - mean).powi(2)).sum::<f64>() / above.len() as f64).sqrt();
        (scatter, above.iter().copied().fold(f64::MIN, f64::max))
    }

    /// How much what rings from `from` seconds on repeats itself: the highest likeness (0 … 1) with itself 2 to 300 ms
    /// later, and after how many ms.
    fn flutter(&self, from: f64, decay: f64) -> (f64, f64) {
        let mut part = self.part(0, from, 15, decay);
        part.resize(1 << 16, 0.0);
        let power: Vec<f64> = spectrum(&part).iter().map(|[re, im]| re * re + im * im).collect();
        let alike = spectrum(&power);
        // (What the whole colour of the sound gives is over after a few ms.)
        let likes = (96..14_400).map(|i| (alike[i][0].abs() / alike[0][0], i as f64 / RATE * 1000.0));
        likes.fold((0.0, 0.0), |most, like| if like.0 > most.0 { like } else { most })
    }

    /// How alike both sides are between two times, −1 … 1.
    fn sides(&self, from: f64, to: f64) -> f64 {
        let part = &self.0[(from * RATE) as usize..(to * RATE) as usize];
        let sum =
            |of: fn(f64, f64) -> f64| -> f64 { part.iter().map(|&[l, r]| of(l.into(), r.into())).sum() };
        sum(|l, r| l * r) / (sum(|l, _| l * l) * sum(|_, r| r * r)).sqrt()
    }

    /// How loud it is against what is heard steadily, in dB.
    fn level(&self) -> f64 {
        10.0 * (self.0.as_flattened().iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / 2.0).log10()
    }
}

/// The rooms of the ready-made chains and a new reverb: decay, pre-delay, size, damping.
const ROOMS: [(&str, [f32; 4]); 3] = [
    ("large church", [5.5, 0.012, 0.9, 0.8]),
    ("next room", [0.6, 0.0, 0.1, 0.3]),
    ("default", [2.2, 0.02, 0.5, 0.6]),
];

/// Run it with `--nocapture` for the numbers.
#[test]
fn a_reverb_is_like_a_room() {
    for (name, values) in ROOMS {
        let [decay, pre_delay, size, damping] = values.map(f64::from);
        let answer = Answer::of(room(values, [20.0, 20_000.0]).into(), decay * 1.3 + 0.7);
        println!("{name}: begins after {:.1} ms, level {:.1} dB", answer.begins() * 1e3, answer.level());
        assert!(answer.begins() < pre_delay + 0.013, "{name}: nothing is heard for {} s", answer.begins());

        // Ever denser until no echo stands out, in a large room later than in a small one.
        let times = [20, 40, 60, 80, 100, 150, 200, 300];
        let density = times.map(|ms| format!("{ms}: {:.2}", answer.density(f64::from(ms) / 1e3)));
        let dense = answer.dense_after(0.9);
        println!("  density {}; 0.9 after {:.0} ms", density.join("  "), dense * 1e3);
        assert!(dense < pre_delay + 0.05 + 0.08 * size, "{name}: {dense}");

        // The middle fades in its time, the bass a little sooner, the treble by the damping, and all between them evenly.
        let bands = [63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
        for range in [20.0, 30.0] {
            let times = bands.map(|freq| answer.decay(freq, range));
            println!("  T{range} {:.2?}", times);
            let near = |at: usize, want: f64| (times[at] / want / decay - 1.0).abs() < 0.2;
            assert!(near(0, 0.8) && near(3, 1.0) && near(7, 1.0 - damping), "{name}: {times:?}");
            assert!(times[3..].is_sorted_by(|a, b| a * 1.05 > *b), "{name}: {times:?}");
        }

        // No tone of its own, no flutter.
        let (late, later) = (answer.ring(decay * 0.3, decay), answer.ring(decay * 0.7, decay));
        let flutter = answer.flutter(decay * 0.3, decay);
        println!("  ring {late:.1?}, later {later:.1?}, flutter {flutter:.2?}");
        assert!(late.0 < 7.0 && later.0 < 7.0, "{name}: {late:?}, {later:?}");
        assert!(flutter.0 < 0.2, "{name}: {flutter:?}");

        let sides = [answer.sides(0.0, 0.1), answer.sides(0.1, decay)];
        println!("  sides early {:.2}, late {:.2}", sides[0], sides[1]);
        assert!(sides.iter().all(|alike| alike.abs() < 0.2), "{name}: {sides:?}");
    }
}

/// Outside the lines, of the reflections too; at the ends of their ranges they are not there.
#[test]
fn the_cuts_of_a_reverb_act_on_all_of_it() {
    let heard = |cuts| through(&mut chain(HZ, &[room([1.0, 0.0, 0.5, 0.0], cuts).into()]), impulse(24_000));
    let (whole, cut) = (heard([20.0, 20_000.0]), heard([400.0, 2000.0]));
    let filters = [
        band(BandShape::LowCut(2), 400.0, 0.0, std::f32::consts::FRAC_1_SQRT_2),
        band(BandShape::HighCut(2), 2000.0, 0.0, std::f32::consts::FRAC_1_SQRT_2),
    ];
    let want = through(&mut chain(HZ, &[eq(&filters)]), whole);
    let differs = cut.as_flattened().iter().zip(want.as_flattened()).position(|(a, b)| (a - b).abs() > 1e-6);
    assert_eq!(differs, None);
}
