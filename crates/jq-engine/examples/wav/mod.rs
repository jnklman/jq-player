//! Files for examples that make something to listen to: 48 kHz, stereo, 32-bit float.

use std::path::Path;
use std::sync::Arc;

use jq_engine::{AudioBuffer, EffectId, EffectParams, EffectSettings, EngineConfig, VoiceParams, engine};

pub const RATE: u32 = 48_000;
/// Bytes before the samples of the files written here.
const HEAD: usize = 44;

pub fn read(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("a file");
    let data = bytes.windows(4).position(|name| name == b"data").expect("a WAV file") + 8;
    bytes[data..].as_chunks::<4>().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect()
}

pub fn write(path: &Path, samples: &[f32]) {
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

/// `dry` through `effects`, with so many seconds of what rings on.
pub fn through(dry: &[f32], effects: &[EffectSettings], tail: usize) -> Vec<f32> {
    let params = |(i, &settings): (usize, &EffectSettings)| EffectParams {
        id: EffectId(i as u64),
        on: true,
        settings,
    };
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, dry.to_vec()));
    let (mut controller, mut mixer) = engine(EngineConfig::new(RATE, 2));
    let effects = effects.iter().enumerate().map(params).collect();
    controller.play(VoiceParams { effects, ..VoiceParams::new(buffer) }).expect("an empty queue");
    let mut heard = vec![0.0; dry.len() + RATE as usize * 2 * tail];
    heard.chunks_mut(1024).for_each(|part| mixer.process(part));
    heard
}
