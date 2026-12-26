//! How a Lo-fi sounds: passes every `dry-*.wav` of a folder (48 kHz, stereo, 32-bit float) through the ready-made chains
//! "Telephone" and "Old radio", as they are and without their Lo-fi, and through each of its values alone, and writes what
//! is heard beside it. Run it with `cargo run --release -p jq-engine --example lofi <folder>`.

mod wav;

use std::path::Path;

use jq_engine::{Band, BandShape, DetectorSettings, EffectKind, EffectSettings, MAX_BANDS};
use wav::{read, through, write};

/// As in jq-show's presets.
fn chains() -> [(&'static str, [EffectSettings; 3]); 2] {
    let chain =
        |[drive, noise, crackle]: [f32; 3], bands: [(BandShape, f32, f32, f32); 3], press: [f32; 3]| {
            let mut narrow = [None; MAX_BANDS];
            for (to, (shape, freq, gain_db, q)) in narrow.iter_mut().zip(bands) {
                *to = Some(Band { shape, freq, gain_db, q });
            }
            let [threshold_db, ratio, gain_db] = press;
            let press = EffectKind::Compressor {
                threshold_db,
                ratio,
                knee_db: 6.0,
                attack: 0.01,
                release: 0.2,
                gain_db,
                detector: DetectorSettings::WHOLE,
            };
            [EffectKind::Lofi { drive, noise, crackle }.into(), EffectKind::Eq(narrow).into(), press.into()]
        };
    use BandShape::{Bell, HighCut, LowCut};
    [
        (
            "telephone",
            chain(
                [0.6, 0.2, 0.0],
                [(LowCut(2), 400.0, 0.0, 0.9), (Bell, 1600.0, 7.0, 1.0), (HighCut(2), 3200.0, 0.0, 0.9)],
                [-28.0, 6.0, 6.0],
            ),
        ),
        (
            "old-radio",
            chain(
                [0.45, 0.35, 0.4],
                [(LowCut(2), 250.0, 0.0, 0.7), (Bell, 900.0, 6.0, 1.2), (HighCut(2), 4500.0, 0.0, 0.7)],
                [-26.0, 5.0, 5.0],
            ),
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
            save(&format!("{name}-old"), &chain[1..]);
            save(&format!("{name}-new"), &chain);
        }
        for (value, name) in ["drive", "noise", "crackle"].into_iter().enumerate() {
            for (setting, share) in [("low", 0.25), ("middle", 0.5), ("high", 1.0)] {
                let [drive, noise, crackle] = std::array::from_fn(|i| if i == value { share } else { 0.0 });
                let alone = EffectKind::Lofi { drive, noise, crackle }.into();
                save(&format!("{name}-{setting}"), &[alone]);
            }
        }
    }
}
