//! Made-up signals: the tone alone, under and beside other sounds, and long stretches without it.

use super::*;
use crate::pilot::{BACKUP_TONE, PRIMARY_TONE};

const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Noise, the same with each run.
struct Random(u64);

impl Random {
    /// Uniform in 0..1.
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((mixed ^ (mixed >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn within(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next()
    }

    /// In ±1.
    fn noise(&mut self) -> f64 {
        self.within(-1.0, 1.0)
    }
}

/// Listens for the primary's tone, as the backup.
struct Rig {
    detector: Detector,
    rate: f64,
    at: u64,
}

impl Rig {
    fn new(rate: u32) -> Self {
        Self { detector: Detector::new(rate, PRIMARY_TONE, BACKUP_TONE), rate: rate.into(), at: 0 }
    }

    /// `ms` of a signal, given by the time in seconds; what is heard then.
    fn hear(&mut self, ms: u64, mut signal: impl FnMut(f64) -> f64) -> (Sense, Sense) {
        let count = (ms as f64 * self.rate / 1000.0) as u64;
        // (In pieces as an odd device gives them.)
        for begin in (self.at..self.at + count).step_by(441) {
            let end = (begin + 441).min(self.at + count);
            self.detector.push((begin..end).map(|i| signal(i as f64 / self.rate) as f32));
        }
        self.at += count;
        let heard = self.detector.heard();
        (heard.other, heard.own)
    }

    fn level(&self) -> f64 {
        self.detector.heard().level_db.unwrap()
    }
}

fn sine(frequency: f64, db: f64) -> impl Fn(f64) -> f64 {
    let gain = 10f64.powf(db / 20.0);
    move |time| (TAU * frequency * time).sin() * gain
}

const NOTHING: (Sense, Sense) = (Sense::Never, Sense::Never);
const HEARD: (Sense, Sense) = (Sense::Heard, Sense::Never);

#[test]
fn a_tone_is_heard_at_all_rates_levels_and_clocks() {
    for rate in RATES {
        for db in [0.0, -20.0, -40.0, -60.0] {
            for clock in [-500e-6, 0.0, 500e-6] {
                let mut rig = Rig::new(rate);
                let tone = sine(PRIMARY_TONE * (1.0 + clock), db);
                assert_eq!(rig.hear(900, &tone), NOTHING, "not at once");
                assert_eq!(rig.hear(300, &tone), HEARD, "{rate} {db} {clock}");
                assert!((rig.level() - db).abs() < 0.1, "{}", rig.level());
                assert_eq!(rig.hear(400, |_| 0.0), HEARD, "nor is it gone at once");
                assert_eq!(rig.hear(250, |_| 0.0), (Sense::Gone, Sense::Never));
                assert_eq!(rig.hear(900, &tone), (Sense::Gone, Sense::Never));
                assert_eq!(rig.hear(300, &tone), HEARD);
            }
        }
    }
}

#[test]
fn each_hears_its_own_and_both_at_once() {
    for rate in [44_100, 192_000] {
        let (other, own) = (sine(PRIMARY_TONE, -40.0), sine(BACKUP_TONE, -3.0));
        assert_eq!(Rig::new(rate).hear(2000, &own), (Sense::Never, Sense::Heard));
        let mut rig = Rig::new(rate);
        assert_eq!(rig.hear(2000, |time| other(time) + own(time)), (Sense::Heard, Sense::Heard));
        assert!((rig.level() + 40.0).abs() < 0.2, "of the other: {}", rig.level());
        assert_eq!(rig.hear(1000, &own), (Sense::Gone, Sense::Heard));
    }
}

#[test]
fn tones_beside_it_are_not_taken_for_it() {
    let off = [1000.0, 2489.0, 2500.0, 2550.0, 2600.0, 2637.0, 3136.0, 3322.0, 10_000.0];
    let near = [-20.0, -10.0, -7.5, -5.0, 5.0, 7.5, 10.0, 20.0, 40.0].map(|by| PRIMARY_TONE + by);
    for rate in [44_100, 48_000, 96_000] {
        for frequency in off.into_iter().chain(near) {
            let mut rig = Rig::new(rate);
            assert_eq!(rig.hear(10_000, sine(frequency, -10.0)), NOTHING, "{frequency} Hz at {rate}");
        }
    }
    // Nor does one keep up a tone that is gone.
    for frequency in near {
        let mut rig = Rig::new(48_000);
        rig.hear(1500, sine(PRIMARY_TONE, -20.0));
        rig.hear(1500, sine(frequency, -20.0));
        assert_ne!(rig.hear(500, sine(frequency, -20.0)).0, Sense::Heard, "{frequency} Hz");
    }
}

#[test]
fn hum_clipping_and_noise_do_not_hide_it() {
    for hertz in [50.0, 60.0] {
        // Hum far louder than the tone, with all its harmonics.
        let hum = move |time: f64| (2.0 * (TAU * hertz * time).sin()).clamp(-1.0, 1.0) * 0.7;
        assert_eq!(Rig::new(48_000).hear(5000, hum), NOTHING);
        let tone = sine(PRIMARY_TONE, -20.0);
        assert_eq!(Rig::new(48_000).hear(1500, |time| hum(time) + tone(time)), HEARD);
    }
    // Driven far too hot.
    for rate in RATES {
        let tone = sine(PRIMARY_TONE, 20.0);
        assert_eq!(Rig::new(rate).hear(1500, |time| tone(time).clamp(-1.0, 1.0)), HEARD);
        let mut random = Random(1);
        // White noise more than 10 dB above it, as of a very bad line.
        let (quiet, mut rig) = (sine(PRIMARY_TONE, -60.0), Rig::new(rate));
        assert_eq!(rig.hear(2500, |time| quiet(time) + random.noise() * 0.004), HEARD, "{rate}");
        assert_eq!(rig.hear(1000, |_| random.noise() * 0.004).0, Sense::Gone);
    }
}

#[test]
fn short_dropouts_do_not_count_and_long_ones_do() {
    let tone = sine(PRIMARY_TONE, -20.0);
    let mut rig = Rig::new(48_000);
    assert_eq!(rig.hear(1500, &tone), HEARD);
    for _ in 0..10 {
        assert_eq!(rig.hear(300, |_| 0.0), HEARD);
        assert_eq!(rig.hear(300, &tone), HEARD);
    }
    // Samples are missing: the tone goes on elsewhere in its turn.
    for _ in 0..20 {
        rig.at += 1234;
        rig.detector.interrupt();
        assert_eq!(rig.hear(300, &tone), HEARD);
    }
    assert_eq!(rig.hear(700, |_| 0.0).0, Sense::Gone);
    assert!(rig.detector.heard().blank);
    rig.hear(100, |_| 1e-6);
    assert!(!rig.detector.heard().blank);
    // What is only there now and then was never heard steadily.
    let mut rig = Rig::new(48_000);
    for _ in 0..20 {
        assert_eq!(rig.hear(800, &tone), NOTHING);
        assert_eq!(rig.hear(200, |_| 0.0), NOTHING);
    }
}

#[test]
fn what_is_covered_is_not_known_to_be_gone() {
    let (tone, mut random) = (sine(PRIMARY_TONE, -40.0), Random(2));
    let mut rig = Rig::new(48_000);
    assert_eq!(rig.hear(1500, &tone), HEARD);
    assert_eq!(rig.hear(1500, |time| tone(time) + random.noise()), NOTHING);
    assert_eq!(rig.hear(1500, &tone), HEARD);
}

#[test]
fn nonsense_does_no_harm() {
    let mut rig = Rig::new(48_000);
    rig.hear(500, |time| if time > 0.2 { f64::NAN } else { f64::INFINITY });
    rig.hear(500, |_| 1e30);
    let tone = sine(PRIMARY_TONE, -20.0);
    assert_eq!(rig.hear(1500, &tone), HEARD);
}

/// Something like music: chords of decaying notes with harmonics and vibrato on a tempered scale, held organ notes, drums
/// and a voice-like buzz whose pitch and formants wander.
struct Music {
    random: Random,
    notes: Vec<Note>,
    tuning: f64,
    next: f64,
    pitch: f64,
    phase: f64,
    drum: f64,
    formant: [f64; 2],
}

struct Note {
    frequency: f64,
    since: f64,
    decay: f64,
    vibrato: f64,
    gain: f64,
    ends: f64,
}

impl Music {
    fn new(seed: u64) -> Self {
        let mut random = Random(seed);
        let tuning = random.within(438.0, 444.0);
        Self {
            random,
            notes: Vec::new(),
            tuning,
            next: 0.0,
            pitch: 140.0,
            phase: 0.0,
            drum: 0.0,
            formant: [0.0; 2],
        }
    }

    fn sample(&mut self, time: f64, rate: f64) -> f64 {
        let random = &mut self.random;
        if time >= self.next {
            self.next = time + random.within(0.1, 0.9);
            self.notes.retain(|note| note.ends > time);
            for _ in 0..(random.next() * 4.0) as usize {
                let key = random.within(-36.0, 38.0).round();
                let is_held = random.next() < 0.3;
                self.notes.push(Note {
                    frequency: self.tuning * 2f64.powf(key / 12.0),
                    since: time,
                    decay: if is_held { 0.0 } else { random.within(0.5, 6.0) },
                    vibrato: if random.next() < 0.5 { 0.0 } else { random.within(0.0, 0.01) },
                    gain: random.within(0.02, 0.15),
                    ends: time + random.within(0.3, 5.0),
                });
            }
            self.drum = random.within(0.0, 0.5);
        }
        let mut sum = 0.0;
        for note in &self.notes {
            let since = time - note.since;
            let turn = note.frequency * since
                + note.frequency * note.vibrato * (TAU * 5.5 * since).sin() / (TAU * 5.5);
            let gain = note.gain * (-note.decay * since).exp();
            sum += (1..=6)
                .filter(|harmonic| note.frequency * f64::from(*harmonic) < 20_000.0)
                .map(|harmonic| (TAU * turn * f64::from(harmonic)).sin() * gain / f64::from(harmonic))
                .sum::<f64>();
        }
        self.drum *= 1.0 - 12.0 / rate;
        self.pitch = (self.pitch + self.random.noise() * 400.0 / rate.sqrt() * 0.2).clamp(80.0, 320.0);
        self.phase = (self.phase + self.pitch / rate).fract();
        // A buzz through a resonance near the tones, where speech has its third formant.
        let (turn, narrow) = (TAU * 2_700.0 / rate, 0.997f64.powf(48_000.0 / rate));
        let buzz = (self.phase * 2.0 - 1.0) * 0.02 + self.random.noise() * 0.002;
        let formed = buzz + 2.0 * narrow * turn.cos() * self.formant[0] - narrow * narrow * self.formant[1];
        self.formant = [formed, self.formant[0]];
        sum + self.random.noise() * self.drum + formed * 0.3
    }
}

/// Counts how often a tone is heard in a signal that has none, piece by piece, and the longest run towards it.
fn false_ones(rate: u32, seconds: u64, mut signal: impl FnMut(f64) -> f64) -> (u32, u32) {
    let (mut rig, mut count, mut longest) = (Rig::new(rate), 0, 0);
    for _ in 0..seconds * 10 {
        rig.hear(100, &mut signal);
        for track in &mut rig.detector.tracks {
            longest = longest.max(track.run);
            if track.sense != Sense::Never {
                count += 1;
                *track = Track::default();
            }
        }
    }
    (count, longest)
}

fn listen_for_false_ones(hours: f64, seed: u64) {
    let seconds = (hours * 3600.0) as u64;
    let rate = 48_000;
    let mut random = Random(seed);
    let white = false_ones(rate, seconds, |_| random.noise());
    // Falls by 6 dB per octave, as rumble does.
    let mut brown = 0.0;
    let red = false_ones(rate, seconds, |_| {
        brown = brown * 0.999 + random.noise() * 0.05;
        brown
    });
    let mut counts = [0; 2];
    let shows = (seconds / 60).max(1);
    for show in 0..shows {
        let mut music = Music::new(seed + show);
        let (count, longest) = false_ones(rate, seconds / shows, |time| music.sample(time, rate.into()));
        counts = [counts[0] + count, counts[1].max(longest)];
    }
    println!("{hours} h each, heard by mistake and longest run of {STEADY}:");
    println!("white noise {white:?}, red noise {red:?}, music and voice {counts:?}");
    assert_eq!((white.0, red.0, counts[0]), (0, 0, 0));
}

#[test]
fn noise_and_music_are_no_tone() {
    listen_for_false_ones(0.05, 1);
}

/// `cargo test --release -p jq-audio hours_of -- --ignored --nocapture`
#[test]
#[ignore = "takes minutes"]
fn hours_of_noise_and_music_are_no_tone() {
    listen_for_false_ones(10.0, 1000);
}

/// How well it is heard under music, and how rarely it is thought gone there.
#[test]
#[ignore = "takes minutes"]
fn a_tone_under_music_for_long() {
    for db in [-20.0, -30.0, -40.0] {
        for music_db in [0.0, -20.0, -40.0] {
            let (tone, gain) = (sine(PRIMARY_TONE, db), 10f64.powf(music_db / 20.0));
            let (mut gone, mut heard, mut turns) = (0, 0, 0);
            for seed in 0..20 {
                let (mut music, mut rig) = (Music::new(seed), Rig::new(48_000));
                for _ in 0..600 {
                    let (other, _) = rig.hear(100, |time| tone(time) + music.sample(time, 48_000.0) * gain);
                    turns += 1;
                    gone += u32::from(other == Sense::Gone);
                    heard += u32::from(other == Sense::Heard);
                }
            }
            println!("tone {db} dB, music {music_db} dB: heard {heard}, thought gone {gone} of {turns}");
        }
    }
}

/// `cargo test --release -p jq-audio cost_of_listening -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn cost_of_listening() {
    for rate in RATES {
        let samples: Vec<f32> = (0..rate * 10)
            .map(|i| sine(PRIMARY_TONE, -20.0)(f64::from(i) / f64::from(rate)) as f32)
            .collect();
        let mut detector = Detector::new(rate, PRIMARY_TONE, BACKUP_TONE);
        let start = std::time::Instant::now();
        detector.push(samples);
        println!("{rate} Hz: {:.2} ms per second", start.elapsed().as_secs_f64() * 100.0);
    }
}
