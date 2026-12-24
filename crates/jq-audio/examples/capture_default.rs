//! Opens the default input for a few seconds and prints its rate, packet size, state and peak; nothing is kept or
//! played. For a look at a real device: `cargo run -p jq-audio --example capture_default -- [host] [device]`.
#![allow(clippy::print_stdout, reason = "that is what it is for")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_audio::{Capture, CaptureSource, CaptureSpec, Channels, InputDevice, list_input_devices};
use jq_engine::{AudioBuffer, EngineConfig, VoiceParams};

fn main() {
    const RATE: u32 = 48_000;
    let mut args = std::env::args().skip(1);
    let device = InputDevice { host: args.next(), device: args.next() };
    match list_input_devices(device.host.as_deref()) {
        Ok(devices) => devices.iter().for_each(|d| println!("{d:?}")),
        Err(e) => println!("no list: {e}"),
    }
    let spec = CaptureSpec { source: CaptureSource::Device(device), sample_rate: RATE };
    let capture = Capture::open(spec, [(0, Channels::STEREO)]);
    // An engine that plays into nowhere, in callbacks of 10 ms.
    let (mut controller, mut mixer) = jq_engine::engine(EngineConfig::new(RATE, 2));
    let buffer = Arc::new(AudioBuffer::live(RATE, 0, AudioBuffer::ENDLESS));
    controller.play(VoiceParams::new(buffer)).expect("a voice");
    let (mut out, mut peak) = ([0.0f32; 960], 0.0f32);
    let start = Instant::now();
    for callback in 1..=500 {
        for (_, reader) in capture.take_readers() {
            println!("reader for {:?}", reader.settings());
            controller.connect_input(0, reader).expect("a slot");
        }
        mixer.process(&mut out);
        controller.poll_events().for_each(drop);
        peak = out.iter().fold(peak, |peak, s| peak.max(s.abs()));
        if callback % 50 == 0 {
            println!("{:?}, peak {:.1} dBFS", capture.state(), 20.0 * std::mem::take(&mut peak).log10());
        }
        let due = start + callback * Duration::from_millis(10);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}
