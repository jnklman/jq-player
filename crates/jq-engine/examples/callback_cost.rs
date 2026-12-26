//! How long the audio callback takes with many effects, and when everything about them changes in one callback, against
//! the time there is for it. Run it with `cargo run --release -p jq-engine --example callback_cost [frames] [rate]`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Band, BandShape, Controller, Curve, DetectorSettings, DuckSettings, EffectId, EffectKind,
    EffectParams, EffectSettings, EffectTarget, EngineConfig, FULL_BIT_DEPTH, FULL_SAMPLE_RATE, Key,
    MAX_DUCKS, Matrix, Mixer, Sends, StereoChoices, StereoSource, VoiceId, VoiceOut, VoiceParams, engine,
    reverb_cost,
};

const VOICES: usize = 64;
const BUSSES: usize = 8;

fn eq(gain_db: f32) -> EffectSettings {
    let band = |i: usize| Band { shape: BandShape::Bell, freq: 60.0 * 2f32.powi(i as i32), gain_db, q: 1.0 };
    EffectKind::Eq(std::array::from_fn(|i| Some(band(i)))).into()
}

fn delay(time: f32) -> EffectSettings {
    EffectKind::Delay { time, feedback: 0.6, high_cut: 5000.0, ping_pong: true }.mixed(1.0, 0.8)
}

const REVERB: EffectSettings = EffectKind::Reverb {
    decay: 3.0,
    pre_delay: 0.05,
    size: 0.7,
    damping: 0.6,
    low_cut: 100.0,
    high_cut: 9000.0,
}
.mixed(1.0, 0.8);
const COMPRESSOR: EffectSettings = EffectKind::Compressor {
    threshold_db: -30.0,
    ratio: 4.0,
    knee_db: 6.0,
    attack: 0.01,
    release: 0.2,
    gain_db: 4.0,
    detector: DetectorSettings::WHOLE,
}
.mixed(0.0, 1.0);
/// The compressor going by a bus, with both cuts.
const KEYED: EffectSettings = EffectKind::Compressor {
    threshold_db: -30.0,
    ratio: 4.0,
    knee_db: 6.0,
    attack: 0.01,
    release: 0.2,
    gain_db: 4.0,
    detector: DetectorSettings { low_cut: 150.0, high_cut: 6000.0, key: Key::Bus(1) },
}
.mixed(0.0, 1.0);
const GATE: EffectSettings = EffectKind::Gate {
    threshold_db: -30.0,
    range_db: -30.0,
    attack: 0.002,
    hold: 0.1,
    release: 0.25,
    detector: DetectorSettings::WHOLE,
}
.mixed(0.0, 1.0);
/// Mostly closed, and with both cuts.
const KEYED_GATE: EffectSettings = EffectKind::Gate {
    threshold_db: 0.0,
    range_db: -80.0,
    attack: 0.002,
    hold: 0.1,
    release: 0.25,
    detector: DetectorSettings { low_cut: 150.0, high_cut: 6000.0, key: Key::Bus(1) },
}
.mixed(0.0, 1.0);
const LOFI: EffectSettings = lofi(FULL_BIT_DEPTH, FULL_SAMPLE_RATE);
const LIMITER: EffectSettings = EffectKind::Limiter { ceiling_db: -6.0, release: 0.1 }.mixed(0.0, 1.0);

/// All it can do, inverted, swapped and wider.
const STEREO: EffectSettings = EffectKind::Stereo {
    width: 1.5,
    choices: StereoChoices { source: StereoSource::Both, swap: true, invert: [true, false] },
}
.mixed(0.0, 1.0);

const fn lofi(bit_depth: f32, sample_rate: f32) -> EffectSettings {
    EffectKind::Lofi { drive: 0.5, bit_depth, sample_rate, noise: 0.3, crackle: 0.5 }.mixed(0.0, 1.0)
}

fn chain(settings: &[EffectSettings]) -> Vec<EffectParams> {
    let effect = |(i, settings): (usize, &EffectSettings)| EffectParams {
        id: EffectId(i as u64),
        on: true,
        settings: *settings,
    };
    settings.iter().enumerate().map(effect).collect()
}

struct Desk {
    controller: Controller,
    mixer: Mixer,
    out: Vec<f32>,
    voices: Vec<VoiceId>,
    slot: Duration,
}

impl Desk {
    /// Many voices on a few busses, `reverbs` of them with one, all with `effects`.
    fn new(rate: u32, frames: usize, effects: &[EffectSettings], reverbs: usize) -> Self {
        let config = EngineConfig { max_voices: VOICES, ..EngineConfig::new(rate, 2) };
        let (mut controller, mixer) = engine(config);
        controller.set_matrix(Matrix::new((0..BUSSES).flat_map(|slot| Matrix::pair(slot, 0))));
        let samples = (0..rate as usize * 20).map(|i| (i as f32 * 0.031).sin() * 0.3).collect();
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(rate, samples));
        let voices = (0..VOICES)
            .map(|i| {
                let mut own = effects.to_vec();
                if i < reverbs {
                    own.push(REVERB);
                }
                let out = VoiceOut::Busses(Sends::to(i % BUSSES, 0.1));
                controller
                    .play(VoiceParams { effects: chain(&own), out, ..VoiceParams::new(buffer.clone()) })
                    .unwrap()
            })
            .collect();
        let slot = Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let mut desk = Self { controller, mixer, out: vec![0.0; frames * 2], voices, slot };
        desk.run(2000);
        desk
    }

    fn callback(&mut self) -> Duration {
        let start = Instant::now();
        self.mixer.process(&mut self.out);
        start.elapsed()
    }

    fn run(&mut self, callbacks: usize) -> Vec<Duration> {
        let taken = (0..callbacks).map(|i| {
            let taken = self.callback();
            if i % 4 == 0 {
                self.controller.poll_events().for_each(drop);
            }
            taken
        });
        let mut taken: Vec<_> = taken.collect();
        taken.sort_unstable();
        taken
    }

    fn show(&self, name: &str, taken: &[Duration]) {
        let share = |taken: Duration| taken.as_secs_f64() / self.slot.as_secs_f64() * 100.0;
        let (median, worst) = (taken[taken.len() / 2], taken[taken.len() - 1]);
        println!(
            "{name:44} median {:7.1} µs ({:5.1} %)   worst {:7.1} µs ({:5.1} %)",
            median.as_secs_f64() * 1e6,
            share(median),
            worst.as_secs_f64() * 1e6,
            share(worst)
        );
    }

    /// The callback that carries out what `change` asks for, several times over.
    fn change(name: &str, make: impl Fn() -> Self, change: impl Fn(&mut Self)) {
        let mut taken = Vec::new();
        let mut after = Vec::new();
        for _ in 0..12 {
            let mut desk = make();
            change(&mut desk);
            taken.push(desk.callback());
            after.push(*desk.run(200).last().unwrap());
        }
        taken.sort_unstable();
        after.sort_unstable();
        let desk = make();
        desk.show(name, &taken);
        desk.show("    the callbacks after it", &after);
    }
}

fn main() {
    let mut given = std::env::args().skip(1).map(|number| number.parse::<u32>().expect("a number"));
    let frames = given.next().unwrap_or(64) as usize;
    let rate = given.next().unwrap_or(48_000);
    let cost = reverb_cost(rate);
    // As many as the program lets cues have (jq-core's budget).
    let reverbs = ((0.15 / cost) as usize).min(VOICES);
    let slot = frames as f64 / f64::from(rate) * 1e6;
    println!("{frames} frames at {rate} Hz: {slot:.0} µs; a reverb {:.2} %, {reverbs} fit", cost * 100.0);

    let some = [eq(6.0), delay(0.4), COMPRESSOR, LIMITER];
    for (name, effects, reverbs) in [
        ("64 voices without effects", &some[..0], 0),
        ("... with an equalizer of 8 bands", &some[..1], 0),
        ("... with a compressor", &[COMPRESSOR][..], 0),
        ("... with a compressor keyed by a bus", &[KEYED][..], 0),
        ("... with a gate", &[GATE][..], 0),
        ("... with a gate keyed by a bus", &[KEYED_GATE][..], 0),
        ("... with a stereo", &[STEREO][..], 0),
        ("... with a Lo-Fi", &[LOFI][..], 0),
        ("... with a Lo-Fi of 8 bits", &[lofi(8.0, FULL_SAMPLE_RATE)][..], 0),
        ("... with a Lo-Fi of 8 kHz and 8 bits", &[lofi(8.0, 8000.0)][..], 0),
        ("... with a Lo-Fi of 32 kHz and 8 bits", &[lofi(8.0, 32_000.0)][..], 0),
        ("... with eq, delay, compressor, limiter", &some[..], 0),
        ("... and as many reverbs as fit", &some[..], reverbs),
    ] {
        let mut desk = Desk::new(rate, frames, effects, reverbs);
        let taken = desk.run(10_000);
        desk.show(name, &taken);
    }

    let mut desk = Desk::new(rate, frames, &[], 0);
    for (slot, &voice) in desk.voices.iter().enumerate().take(MAX_DUCKS) {
        let settings = DuckSettings {
            gain: 0.5,
            threshold: 0.1,
            release_threshold: 0.05,
            hold_frames: 4800,
            attack_frames: 480,
            attack_curve: Curve::S,
            release_frames: 4800,
            release_curve: Curve::S,
            low_cut: true,
        };
        desk.controller.set_duck_slot(slot, settings).unwrap();
        desk.controller.set_duck_links(voice, 1 << slot, 0).unwrap();
    }
    let taken = desk.run(10_000);
    desk.show("... without effects, each ducking by its level", &taken);

    // As the program does with the effects of the chain that is open.
    let mut desk = Desk::new(rate, frames, &some, 0);
    let looked_at = EffectTarget::Voice(desk.voices[0]);
    let mut readers: Vec<_> = (0..some.len() as u64)
        .map(|id| desk.controller.tap_effect(looked_at, EffectId(id)).unwrap().unwrap())
        .collect();
    let mut taken = Vec::new();
    for _ in 0..100 {
        taken.extend(desk.run(100));
        readers.iter_mut().for_each(|reader| reader.read(|_| ()));
    }
    taken.sort_unstable();
    desk.show("... without reverbs, one chain looked at", &taken);

    let make = || Desk::new(rate, frames, &some, reverbs);
    let set_all = |desk: &mut Desk, effects: &[EffectSettings]| {
        for (i, voice) in desk.voices.clone().into_iter().enumerate() {
            let mut own = effects.to_vec();
            if i < reverbs {
                own.push(REVERB);
            }
            desk.controller.set_effects(EffectTarget::Voice(voice), &chain(&own)).unwrap();
        }
    };
    Desk::change("all delays 0.4 -> 4 s at once", make, |desk| {
        set_all(desk, &[eq(6.0), delay(4.0), COMPRESSOR, LIMITER]);
    });
    Desk::change("all chains turned round at once", make, |desk| {
        for voice in desk.voices.clone() {
            let mut turned = chain(&some);
            turned.reverse();
            desk.controller.set_effects(EffectTarget::Voice(voice), &turned).unwrap();
        }
    });
    Desk::change("all effects taken out at once", make, |desk| {
        for voice in desk.voices.clone() {
            desk.controller.set_effects(EffectTarget::Voice(voice), &[]).unwrap();
        }
    });
    Desk::change("all values changed at once", make, |desk| {
        set_all(desk, &[eq(-6.0), delay(0.3), COMPRESSOR, LIMITER]);
    });
    Desk::change("STOP ALL", make, |desk| desk.controller.stop_all().unwrap());
    Desk::change("a fade of all", make, |desk| {
        desk.controller.fade_all(Duration::from_millis(100), Curve::S).unwrap();
    });
}
