//! How a Lo-fi sounds: passes every `dry-*.wav` of a folder (48 kHz, stereo, 32-bit float) through the ready-made chains
//! "Telephone", "Old telephone" and "Old radio" and through each value of a Lo-fi alone, and writes what is heard beside it. Run it with
//! `cargo run --release -p jq-engine --example lofi <folder>`.

mod wav;

use std::path::Path;

use jq_engine::{
    Band, BandShape, DetectorSettings, EffectKind, EffectSettings, FULL_BIT_DEPTH, FULL_SAMPLE_RATE,
    MAX_BANDS,
};
use wav::{read, through, write};

fn eq(bands: [(BandShape, f32, f32, f32); 3]) -> EffectSettings {
    let mut all = [None; MAX_BANDS];
    for (to, (shape, freq, gain_db, q)) in all.iter_mut().zip(bands) {
        *to = Some(Band { shape, freq, gain_db, q });
    }
    EffectKind::Eq(all).into()
}

fn compressor(threshold_db: f32, [attack, release]: [f32; 2], gain_db: f32) -> EffectSettings {
    let detector = DetectorSettings::WHOLE;
    EffectKind::Compressor { threshold_db, ratio: 5.0, knee_db: 6.0, attack, release, gain_db, detector }
        .into()
}

fn lofi(shares: [f32; 3]) -> EffectSettings {
    grit(shares, FULL_BIT_DEPTH, FULL_SAMPLE_RATE)
}

fn grit([drive, noise, crackle]: [f32; 3], bit_depth: f32, sample_rate: f32) -> EffectSettings {
    EffectKind::Lofi { drive, bit_depth, sample_rate, noise, crackle }.into()
}

/// As in jq-show's presets.
fn chains() -> [(&'static str, [EffectSettings; 4]); 3] {
    use BandShape::{Bell, HighCut, LowCut};
    let line = |bell| eq([(LowCut(4), 300.0, 0.0, 0.7), bell, (HighCut(8), 3400.0, 0.0, 0.7)]);
    [
        (
            "telephone",
            [
                line((Bell, 2000.0, 7.0, 0.8)),
                compressor(-30.0, [0.005, 0.15], 7.0),
                grit([0.0; 3], 8.0, 8000.0),
                line((Bell, 1000.0, 3.0, 1.2)),
            ],
        ),
        (
            "old-telephone",
            [
                compressor(-30.0, [0.005, 0.15], 3.0),
                eq([(LowCut(4), 400.0, 0.0, 0.7), (Bell, 1500.0, 5.0, 0.8), (HighCut(4), 3000.0, 0.0, 0.7)]),
                lofi([0.8, 0.0, 0.0]),
                eq([(LowCut(4), 400.0, 0.0, 0.7), (Bell, 1100.0, 6.0, 1.8), (HighCut(8), 2800.0, 0.0, 0.7)]),
            ],
        ),
        (
            "old-radio",
            [
                lofi([0.75, 0.0, 0.0]),
                eq([(LowCut(4), 250.0, 0.0, 0.7), (Bell, 900.0, 7.5, 1.2), (HighCut(2), 3400.0, 0.0, 0.7)]),
                compressor(-28.0, [0.01, 0.2], 6.0),
                lofi([0.0, 0.53, 0.5]),
            ],
        ),
    ]
}

/// The levels (dBFS RMS) of `samples` where there is a sound in `dry`, and where that is silent.
fn levels(samples: &[f32], dry: &[f32]) -> [f32; 2] {
    let power = |part: &[f32]| part.iter().map(|sample| sample * sample).sum::<f32>() / part.len() as f32;
    let parts = samples.chunks(4800).zip(dry.chunks(4800)).map(|(part, dry)| (power(part), power(dry)));
    let (loud, silent): (Vec<_>, Vec<_>) = parts.partition(|(_, dry)| *dry > 1e-5);
    [loud, silent].map(|parts| {
        10.0 * (parts.iter().map(|(power, _)| power).sum::<f32>() / parts.len().max(1) as f32).log10()
    })
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder with dry-*.wav");
    let mut files: Vec<_> =
        std::fs::read_dir(&folder).expect("a folder").map(|file| file.expect("a file").path()).collect();
    files.sort();
    for path in files {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let Some(of) = name.strip_prefix("dry-") else { continue };
        let dry = read(&path);
        println!("{of}: {:.1} dBFS", levels(&dry, &dry)[0]);
        let save = |name: &str, effects: &[EffectSettings]| {
            let heard = through(&dry, effects, 1);
            let peak = heard.iter().fold(0f32, |peak, sample| peak.max(sample.abs()));
            let [loud, rests] = levels(&heard, &dry);
            println!("  {name}: {loud:.1} dBFS, {rests:.1} in rests, peak {:.1}", 20.0 * peak.log10());
            write(&Path::new(&folder).join(format!("{of}-{name}.wav")), &heard);
        };
        for (name, chain) in chains() {
            save(name, &chain);
        }
        for (value, name) in ["drive", "noise", "crackle"].into_iter().enumerate() {
            for percent in [25, 50, 75, 100] {
                let share = percent as f32 / 100.0;
                let alone = lofi(std::array::from_fn(|i| if i == value { share } else { 0.0 }));
                save(&format!("{name}-{percent:03}"), &[alone]);
            }
        }
        for bits in [8, 6, 5, 4, 3] {
            save(&format!("bit-depth-{bits:02}"), &[grit([0.0; 3], bits as f32, FULL_SAMPLE_RATE)]);
        }
        for hz in [16_000, 8000, 4000, 2000] {
            save(&format!("sample-rate-{hz:05}"), &[grit([0.0; 3], FULL_BIT_DEPTH, hz as f32)]);
        }
    }
}
