//! The stream of an output: its callback, from the mixer to the device's samples, and its errors.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cpal::traits::DeviceTrait;
use cpal::{Device, FromSample, SizedSample, StreamConfig};
use jq_i18n::Detail;

use super::null::Lent;
use super::{MIN_ENGINE_CHANNELS, Shared};
use crate::error::AudioError;
use crate::realtime;
use crate::watch::{Pulse, failure_code};

/// Largest callback buffer the scratch space is sized for (frames).
const MAX_CALLBACK_FRAMES: usize = 8192;

/// Stream errors kept for display.
pub(super) const MAX_ERRORS: usize = 32;

/// White noise for the keep-alive signal: xorshift, no allocation, cheap
/// enough for every sample of the audio thread.
struct Noise(u32);

impl Default for Noise {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Noise {
    /// Uniform in ±1.
    fn sample(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        // The top 24 bits as a fraction in [0, 1), then centred.
        (x >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }
}

/// A mixed sample in the device's format. Full scale is one step too high
/// for an integer: cpal's I24 would wrap around to the most negative value (a
/// loud click at every clipped peak), so integers stop just below it.
fn device_sample<T: SizedSample + FromSample<f32>>(s: f32) -> T {
    const INT_MAX: f32 = 1.0 - 1.0 / (1 << 23) as f32;
    T::from_sample(if T::FORMAT.is_float() { s } else { s.min(INT_MAX) })
}

/// How long after a callback of `frames` its last frame is heard, in microseconds: the first is by `delay`; 0 if the
/// device does not say.
fn latency_micros(delay: Option<Duration>, frames: u32, rate: u32) -> u32 {
    let Some(delay) = delay.filter(|delay| !delay.is_zero()) else { return 0 };
    let buffer = u64::from(frames) * 1_000_000 / u64::from(rate.max(1));
    u32::try_from(delay.as_micros() as u64 + buffer).unwrap_or(0)
}

pub(super) fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut lent: Lent,
    shared: Arc<Shared>,
    pulse: Arc<Pulse>,
    pro_audio: bool,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let rate = config.sample_rate;
    // The mixer's channels; more than the stream's only for a mono device,
    // which gets the mean of the first pair.
    let engine_channels = channels.max(MIN_ENGINE_CHANNELS as usize);
    let mut scratch = vec![0.0f32; MAX_CALLBACK_FRAMES * engine_channels];
    let beat = pulse.clone();
    let frames = shared.clone();
    // The callback thread joins MMCSS in its first callback (one system call
    // per stream, before any audio of it is due).
    let mut join_pro_audio = pro_audio;
    let mut noise = Noise::default();
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], info| {
            if std::mem::take(&mut join_pro_audio) {
                realtime::join_pro_audio();
            }
            beat.beats.fetch_add(1, Ordering::Relaxed);
            let count = (data.len() / channels) as u32;
            frames.callback_frames.store(count, Ordering::Relaxed);
            frames.callbacks.fetch_add(1, Ordering::Relaxed);
            let told = info.timestamp();
            let delay = told.playback.checked_duration_since(told.callback);
            frames.latency.store(latency_micros(delay, count, rate), Ordering::Relaxed);
            let keep_alive = f32::from_bits(frames.keep_alive.load(Ordering::Relaxed));
            let mut out_sample = |s: f32| {
                let s = if keep_alive > 0.0 { (s + noise.sample() * keep_alive).clamp(-1.0, 1.0) } else { s };
                device_sample(s)
            };
            if engine_channels == channels {
                for out in data.chunks_mut(scratch.len()) {
                    let buf = &mut scratch[..out.len()];
                    lent.process(buf);
                    for (o, s) in out.iter_mut().zip(buf.iter()) {
                        *o = out_sample(*s);
                    }
                }
            } else {
                for out in data.chunks_mut(MAX_CALLBACK_FRAMES) {
                    let buf = &mut scratch[..out.len() * engine_channels];
                    lent.process(buf);
                    for (o, frame) in out.iter_mut().zip(buf.chunks_exact(engine_channels)) {
                        *o = out_sample((frame[0] + frame[1]) * 0.5);
                    }
                }
            }
        },
        move |err: cpal::Error| stream_error(&err, &pulse, &shared),
        None,
    )?;
    Ok(stream)
}

/// A stream's error callback. Never blocks: if the list is busy, the error is
/// dropped. Some hosts call it on the audio thread: xruns (the storm case)
/// are only counted, of the rare other errors the first few between two
/// `take_errors` are formatted. An error that ends the stream is only
/// marked: the device is then reported lost, which would say it twice.
fn stream_error(err: &cpal::Error, pulse: &Pulse, shared: &Shared) {
    let kind = err.kind();
    let code = failure_code(kind);
    if code != 0 {
        pulse.failure.store(code, Ordering::Relaxed);
        return;
    }
    if matches!(kind, cpal::ErrorKind::Xrun) {
        shared.xruns.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if shared.error_count.fetch_add(1, Ordering::Relaxed) >= MAX_ERRORS as u32 {
        return;
    }
    if let Ok(mut e) = shared.errors.try_lock() {
        e.push(Detail::text(err.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use cpal::I24;

    use super::*;

    #[test]
    fn a_lost_device_is_marked_not_listed_as_an_error() {
        let (pulse, shared) = (Pulse::default(), Shared::default());
        stream_error(&cpal::ErrorKind::DeviceNotAvailable.into(), &pulse, &shared);
        assert_eq!(pulse.failure.load(Ordering::Relaxed), 1);
        assert!(shared.errors.lock().unwrap().is_empty());
        // Other errors are listed and end nothing.
        let pulse = Pulse::default();
        stream_error(&cpal::ErrorKind::BackendError.into(), &pulse, &shared);
        assert_eq!(pulse.failure.load(Ordering::Relaxed), 0);
        assert_eq!(shared.errors.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_latency_is_that_of_the_last_frame_or_not_known() {
        let delay = |ms| Some(Duration::from_millis(ms));
        assert_eq!(latency_micros(delay(10), 480, 48_000), 20_000);
        for unknown in [None, delay(0), delay(1 << 40)] {
            assert_eq!(latency_micros(unknown, 480, 48_000), 0);
        }
    }

    #[test]
    fn keep_alive_noise_is_centred_white_and_never_digital_zero() {
        let mut noise = Noise::default();
        let samples: Vec<f32> = (0..48_000).map(|_| noise.sample()).collect();
        assert!(samples.iter().all(|s| s.abs() <= 1.0));
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        assert!(mean.abs() < 0.02, "mean {mean}");
        // Even at −84 dBFS (two steps of 16 bits) it survives a 16-bit
        // output: most samples are not 0, no long stretch of zeros.
        let peak = 2.0 / 32768.0;
        let ints: Vec<i16> =
            samples.iter().map(|&s| <i16 as FromSample<f32>>::from_sample_(s * peak)).collect();
        assert!(ints.iter().filter(|&&i| i != 0).count() > samples.len() / 3);
        assert!(ints.split(|&i| i != 0).map(<[i16]>::len).max().unwrap_or(0) < 20);
        assert!(ints.iter().all(|i| i.abs() <= 2));
    }

    #[test]
    fn full_scale_does_not_wrap_around_in_any_format() {
        assert_eq!((device_sample::<f32>(1.0), device_sample::<f32>(-1.0)), (1.0, -1.0));
        assert_eq!((device_sample::<i16>(1.0), device_sample::<i16>(-1.0)), (i16::MAX, i16::MIN));
        assert_eq!((device_sample::<u16>(1.0), device_sample::<u16>(-1.0)), (u16::MAX, u16::MIN));
        assert!(device_sample::<i32>(1.0) > i32::MAX - 512);
        let i24 = |s| device_sample::<I24>(s).inner();
        assert_eq!((i24(1.0), i24(0.5), i24(-1.0)), ((1 << 23) - 1, 1 << 22, -(1 << 23)));
    }
}
