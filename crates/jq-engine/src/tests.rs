//! The engine, sample by sample: what the mixer gives for the voices, busses and ducks it is told.

use std::sync::Arc;
use std::time::Duration;

use crate::*;

mod arrangements;
mod basics;
mod busses;
mod ducks;
mod fades;
mod loops;
mod meters;
mod near_end;
mod pause;
mod rate;
mod streaming;

const RATE: u32 = 1000;

/// Buffer whose left sample at frame `i` is `i / 1000`, right is negated, so
/// the output reveals exactly which frame was played.
fn ramp_buffer(frames: usize) -> Arc<AudioBuffer> {
    let samples = (0..frames).flat_map(|i| [i as f32 / 1000.0, -(i as f32) / 1000.0]).collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples))
}

fn constant_buffer(frames: usize, value: f32) -> Arc<AudioBuffer> {
    Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![value; frames * 2]))
}

fn setup(channels: usize) -> (Controller, Mixer) {
    engine(EngineConfig { report_rate_hz: 1, ..EngineConfig::new(RATE, channels) })
}

/// Renders `frames` frames and returns the left channel as played frame indices.
fn played_frames(mixer: &mut Mixer, frames: usize) -> Vec<i32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| (f[0] * 1000.0).round() as i32).collect()
}

fn finished(ctl: &mut Controller) -> Vec<VoiceId> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Finished { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

fn vamp(start: usize, end: usize) -> LoopRegion {
    LoopRegion { start, end, repeats: None, delay: 0 }
}

/// Whether `a` and `b` are the same levels, to rounding.
fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
}

/// A stream of `chunks` chunks whose left sample at frame `i` is `i / 1e6`;
/// only the chunks in `loaded` are present.
fn stream_buffer(chunks: usize, loaded: &[usize]) -> (Arc<AudioBuffer>, Arc<stream::StreamData>) {
    let frames = chunks * stream::CHUNK_FRAMES;
    let data = Arc::new(stream::StreamData::new(frames));
    for &c in loaded {
        let from = c * stream::CHUNK_FRAMES;
        let samples = (from..from + stream::CHUNK_FRAMES).flat_map(|i| [i as f32 / 1e6, 0.0]).collect();
        assert!(data.store(c, samples).is_none());
    }
    (Arc::new(AudioBuffer::streamed(RATE, data.clone())), data)
}

fn left(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[0]).collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

/// Envelope, pan and rate of the `Frozen` events among the pending ones.
fn frozen(ctl: &mut Controller) -> Vec<(Held, f32, f32, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Frozen { ramp, envelope, pan, rate, .. } => Some((ramp, envelope, pan, rate)),
            _ => None,
        })
        .collect()
}

/// Kinds of the notifications among the pending events, in order: `N` for
/// `NearEnd`, `X` for a loop exit, `L` for the last one, `F` for `Finished`.
fn notifications(ctl: &mut Controller) -> String {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::NearEnd(_) => Some('N'),
            Event::LoopExited { last: false, .. } => Some('X'),
            Event::LoopExited { last: true, .. } => Some('L'),
            Event::Finished { .. } => Some('F'),
            _ => None,
        })
        .collect()
}

/// Right channel of a constant 1.0 buffer: 1 − pan (for pan ≤ 0).
fn right(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[1]).collect()
}

const HZ: u32 = 48_000;

fn setup_hz(stretchers: usize) -> (Controller, Mixer) {
    engine(EngineConfig { stretchers, prime_ratio: 16, ..EngineConfig::new(HZ, 2) })
}

fn sine_buffer(freq: f32, secs: f32) -> Arc<AudioBuffer> {
    let frames = (secs * HZ as f32) as usize;
    let samples = (0..frames)
        .flat_map(|i| {
            let s = (std::f32::consts::TAU * freq * i as f32 / HZ as f32).sin() * 0.5;
            [s, s]
        })
        .collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples))
}

/// Renders in callbacks of 256 frames until the voice ends (or `limit`
/// frames); the left channel and the frames until `Finished`.
fn render_until_finished(ctl: &mut Controller, mix: &mut Mixer, limit: usize) -> (Vec<f32>, Option<usize>) {
    let mut left = Vec::new();
    let mut end = None;
    while left.len() < limit && end.is_none() {
        let mut out = vec![0.0; 256 * 2];
        mix.process(&mut out);
        left.extend(out.chunks(2).map(|f| f[0]));
        if ctl.poll_events().any(|e| matches!(e, Event::Finished { .. })) {
            end = Some(left.len());
        }
    }
    (left, end)
}

/// Frequency from the rising zero crossings.
fn frequency_of(left: &[f32]) -> f32 {
    let crossings: Vec<usize> = (1..left.len()).filter(|&i| left[i - 1] < 0.0 && left[i] >= 0.0).collect();
    let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
    (crossings.len() - 1) as f32 * HZ as f32 / (last - first) as f32
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

/// `got[from..to]` follows `first + i * step`.
fn follows(got: &[f32], from: usize, to: usize, first: f32, step: f32) -> bool {
    (from..to).all(|i| (got[i] - (first + (i - from) as f32 * step)).abs() < 0.01)
}

/// Counts allocations and frees of the current thread while armed.
pub mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    pub struct Counting;

    thread_local! {
        static ARMED: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    fn count() {
        if ARMED.with(Cell::get) {
            COUNT.with(|c| c.set(c.get() + 1));
        }
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    /// Allocations and frees `f` makes on this thread.
    pub fn allocations(f: impl FnOnce()) -> usize {
        COUNT.with(|c| c.set(0));
        ARMED.with(|a| a.set(true));
        f();
        ARMED.with(|a| a.set(false));
        COUNT.with(Cell::get)
    }
}

#[global_allocator]
static ALLOC: counting::Counting = counting::Counting;

fn delayed(start: usize, end: usize, repeats: Option<u32>, delay: i64) -> LoopRegion {
    LoopRegion { start, end, repeats, delay }
}

/// Level of every 5 ms of `left`.
fn levels(left: &[f32]) -> Vec<f32> {
    left.chunks(240).map(rms).collect()
}

/// The clamped fades of the pieces of `buffer`, as (before, after).
fn fades(buffer: &AudioBuffer) -> Vec<(u32, u32)> {
    buffer.arrangement().unwrap().pieces().map(|(_, p)| (p.before, p.after)).collect()
}

/// A voice of `value` to `sends`.
fn sent(value: f32, sends: Sends) -> VoiceParams {
    let mut p = VoiceParams::new(constant_buffer(2000, value));
    p.out = VoiceOut::Busses(sends);
    p
}

fn point(slot: usize, side: Side, channel: usize, gain: f32) -> Crosspoint {
    Crosspoint { slot, side, channel, gain }
}

/// Each bus on a pair of its own, in the order of their slots.
fn pairs(busses: usize) -> Matrix {
    Matrix::new((0..busses).flat_map(|slot| Matrix::pair(slot, slot * 2)))
}

/// The samples of `channel` over the next `frames`.
fn channel(mixer: &mut Mixer, channel: usize, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[channel]).collect()
}

fn all_close(got: &[f32], want: impl Fn(usize) -> f32) -> bool {
    got.iter().enumerate().all(|(i, &g)| close(g, want(i)))
}

/// The next `frames` of the first `N` busses, each on a pair of its own (see [`pairs`]).
fn heard<const N: usize>(mixer: &mut Mixer, frames: usize) -> Vec<[f32; N]> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| std::array::from_fn(|bus| f[bus * 2])).collect()
}

fn metered(max_voices: usize) -> (Controller, Mixer) {
    engine(EngineConfig { report_rate_hz: 100, max_voices, ..EngineConfig::new(RATE, 2) })
}

/// A voice of silence but for `value` at these frames, on both sides.
fn clicks(frames: usize, at: &[(usize, f32)], sends: Sends) -> VoiceParams {
    let mut samples = vec![0.0; frames * 2];
    for &(frame, value) in at {
        samples[frame * 2..][..2].fill(value);
    }
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(sends);
    p
}

/// Fills the event queue of an engine with one voice, which plays, and two channels up to what is reserved for events that must not be
/// lost. The rejected ones make no sound.
fn fill_events(ctl: &mut Controller, mix: &mut Mixer) {
    for plays in [1000, 1000, 1000, 1000, 138] {
        for _ in 0..plays {
            ctl.play(sent(0.0, Sends::NONE)).unwrap();
        }
        mix.process(&mut [0.0; 2]);
    }
}
