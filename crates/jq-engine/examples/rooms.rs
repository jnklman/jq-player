//! How the reverbs sound: passes every `dry-*.wav` of a folder (48 kHz, stereo, 32-bit float) through the rooms of the
//! ready-made chains and through a new reverb, and writes what is heard beside it. Run it with
//! `cargo run --release -p jq-engine --example rooms <folder> [name]`; `name` goes into the names of the files.

use std::path::Path;

use jq_engine::{Band, BandShape, EffectKind, EffectSettings};

mod wav;

use wav::{read, through, write};

/// Seconds of what rings on.
const TAIL: usize = 7;

/// The room alone and the chain with it, of which the last effect is the room (as in jq-show's presets).
fn chains() -> [(&'static str, Vec<EffectSettings>); 3] {
    let band = |shape, freq, gain_db| Some(Band { shape, freq, gain_db, q: 0.7 });
    let mut wall = [None; jq_engine::MAX_BANDS];
    wall[0] = band(BandShape::LowShelf, 150.0, 3.0);
    wall[1] = band(BandShape::HighCut(2), 500.0, 0.0);
    let room = |decay, pre_delay, size, damping| EffectKind::Reverb {
        decay,
        pre_delay,
        size,
        damping,
        low_cut: 20.0,
        high_cut: 20_000.0,
    };
    let (church, next_room) = (room(5.0, 0.012, 0.92, 0.8), room(0.6, 0.0, 0.1, 0.3));
    let new = room(2.2, 0.02, 0.5, 0.6);
    [
        ("large-church", vec![church.mixed(1.0, 0.48)]),
        ("next-room", vec![EffectKind::Eq(wall).into(), next_room.mixed(1.0, 0.4)]),
        ("default", vec![new.mixed(1.0, 0.3)]),
    ]
}

fn main() {
    let mut given = std::env::args().skip(1);
    let folder = given.next().expect("a folder with dry-*.wav");
    let name = given.next().unwrap_or_else(|| "now".into());
    let files = std::fs::read_dir(&folder).expect("a folder").map(|file| file.expect("a file").path());
    let is_dry = |path: &Path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("dry-") && name.ends_with(".wav")
    };
    for path in files.filter(|path| is_dry(path)) {
        let dry = read(&path);
        let of = path.file_stem().unwrap_or_default().to_string_lossy().replace("dry-", "");
        for (chain, effects) in chains() {
            let mut alone = effects.clone();
            if let Some(room) = alone.last_mut() {
                (room.dry, room.wet) = (0.0, 1.0);
            }
            write(
                &Path::new(&folder).join(format!("{of}-{chain}-{name}.wav")),
                &through(&dry, &effects, TAIL),
            );
            write(
                &Path::new(&folder).join(format!("{of}-{chain}-{name}-room-only.wav")),
                &through(&dry, &alone, TAIL),
            );
        }
    }
}
