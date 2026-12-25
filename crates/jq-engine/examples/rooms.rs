//! How the reverbs sound: passes every `dry-*.wav` of a folder (48 kHz, stereo, 32-bit float) through the rooms of the
//! ready-made chains and through a new reverb, and writes what is heard beside it. Run it with
//! `cargo run --release -p jq-engine --example rooms <folder> [name]`; `name` goes into the names of the files.

use std::path::Path;
use std::sync::Arc;

use jq_engine::{
    AudioBuffer, Band, BandShape, EffectId, EffectKind, EffectParams, EffectSettings, EngineConfig,
    VoiceParams, engine,
};

const RATE: u32 = 48_000;
/// Bytes before the samples of the files written here.
const HEAD: usize = 44;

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
    let (church, next_room) = (room(5.5, 0.012, 0.9, 0.8), room(0.6, 0.0, 0.1, 0.3));
    let new = room(2.2, 0.02, 0.5, 0.6);
    [
        ("large-church", vec![church.mixed(1.0, 0.8)]),
        ("next-room", vec![EffectKind::Eq(wall).into(), next_room.mixed(1.0, 0.4)]),
        ("default", vec![new.mixed(1.0, 0.3)]),
    ]
}

fn read(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("a file");
    let data = bytes.windows(4).position(|name| name == b"data").expect("a WAV file") + 8;
    bytes[data..].as_chunks::<4>().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect()
}

fn write(path: &Path, samples: &[f32]) {
    let size = (samples.len() * 4) as u32;
    let mut bytes = Vec::with_capacity(HEAD + samples.len() * 4);
    bytes.extend(b"RIFF");
    bytes.extend((size + HEAD as u32 - 8).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    // Floating point, two channels of 32 bits.
    bytes.extend([3u16, 2].map(u16::to_le_bytes).as_flattened());
    bytes.extend([RATE, RATE * 8].map(u32::to_le_bytes).as_flattened());
    bytes.extend([8u16, 32].map(u16::to_le_bytes).as_flattened());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    std::fs::write(path, bytes).expect("a folder to write to");
}

/// `dry` through `effects`, with 7 s of what rings on.
fn through(dry: &[f32], effects: &[EffectSettings]) -> Vec<f32> {
    let params = |(i, &settings): (usize, &EffectSettings)| EffectParams {
        id: EffectId(i as u64),
        on: true,
        settings,
    };
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, dry.to_vec()));
    let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
    let effects = effects.iter().enumerate().map(params).collect();
    controller.play(VoiceParams { effects, ..VoiceParams::new(buffer) }).expect("an empty queue");
    let mut heard = vec![0.0; dry.len() + RATE as usize * 2 * 7];
    heard.chunks_mut(1024).for_each(|part| mixer.process(part));
    heard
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
            write(&Path::new(&folder).join(format!("{of}-{chain}-{name}.wav")), &through(&dry, &effects));
            write(
                &Path::new(&folder).join(format!("{of}-{chain}-{name}-room-only.wav")),
                &through(&dry, &alone),
            );
        }
    }
}
