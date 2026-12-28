//! The stream of an output: its callback, from the mixer to the device's samples, and its errors.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cpal::traits::DeviceTrait;
use cpal::{Device, FromSample, SizedSample, StreamConfig};
use jq_i18n::Detail;

use super::null::Lent;
use super::pilot::Pilot;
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

/// What a callback plays: the mixer's sound, the pilot tone and the keep-alive noise.
pub(super) struct Player {
    lent: Lent,
    shared: Arc<Shared>,
    /// Of the device.
    channels: usize,
    /// The mixer's; more than the device's only for a mono one, which gets the mean of the first pair.
    engine_channels: usize,
    scratch: Vec<f32>,
    noise: Noise,
    pilot: Pilot,
}

impl Player {
    pub(super) fn new(lent: Lent, shared: Arc<Shared>, channels: u16, rate: u32) -> Self {
        shared.stream_channels.store(channels.into(), Ordering::Relaxed);
        let channels = usize::from(channels);
        let engine_channels = channels.max(MIN_ENGINE_CHANNELS as usize);
        let pilot = Pilot::new(shared.clone(), rate);
        let scratch = vec![0.0f32; MAX_CALLBACK_FRAMES * engine_channels];
        Self { lent, shared, channels, engine_channels, scratch, noise: Noise::default(), pilot }
    }

    fn frames_of<T>(&self, data: &[T]) -> u32 {
        (data.len() / self.channels) as u32
    }

    /// The callback's work (audio thread).
    pub(super) fn fill<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        let frames = self.frames_of(data);
        self.shared.callback_frames.store(frames, Ordering::Relaxed);
        self.shared.callbacks.fetch_add(1, Ordering::Relaxed);
        let keep_alive = f32::from_bits(self.shared.keep_alive.load(Ordering::Relaxed));
        let noise = &mut self.noise;
        let mut out_sample = |s: f32| {
            let s = if keep_alive > 0.0 { (s + noise.sample() * keep_alive).clamp(-1.0, 1.0) } else { s };
            device_sample(s)
        };
        self.pilot.begin(frames as usize);
        if self.engine_channels == self.channels {
            for out in data.chunks_mut(self.scratch.len()) {
                let buf = &mut self.scratch[..out.len()];
                self.lent.process(buf);
                self.pilot.play(buf, self.channels);
                for (o, s) in out.iter_mut().zip(buf.iter()) {
                    *o = out_sample(*s);
                }
            }
        } else {
            for out in data.chunks_mut(MAX_CALLBACK_FRAMES) {
                let buf = &mut self.scratch[..out.len() * self.engine_channels];
                self.lent.process(buf);
                // The mean stands in the first half from here on, as the device has it.
                for i in 0..out.len() {
                    buf[i] = (buf[2 * i] + buf[2 * i + 1]) * 0.5;
                }
                self.pilot.play(&mut buf[..out.len()], 1);
                for (o, s) in out.iter_mut().zip(buf.iter()) {
                    *o = out_sample(*s);
                }
            }
        }
    }
}

pub(super) fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    lent: Lent,
    shared: Arc<Shared>,
    pulse: Arc<Pulse>,
    pro_audio: bool,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    // The callback thread joins MMCSS in its first callback (one system call
    // per stream, before any audio of it is due).
    let mut join_pro_audio = pro_audio;
    let (beat, rate) = (pulse.clone(), config.sample_rate);
    let mut player = Player::new(lent, shared.clone(), config.channels, rate);
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], info| {
            if std::mem::take(&mut join_pro_audio) {
                realtime::join_pro_audio();
            }
            beat.beats.fetch_add(1, Ordering::Relaxed);
            let told = info.timestamp();
            let delay = told.playback.checked_duration_since(told.callback);
            let latency = latency_micros(delay, player.frames_of(data), rate);
            player.shared.latency.store(latency, Ordering::Relaxed);
            player.fill(data);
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

    use std::time::Duration as Span;

    use jq_engine::EngineConfig;

    use crate::output::ToneOut;
    use crate::output::null::Home;
    use crate::output::patience::Waits;

    const RATE: u32 = 48_000;

    /// How a device calls: with so many frames each time, at this rate. The shorter ones are over long before a fade is.
    const DEVICES: [(usize, u32); 7] = [
        (32, 48_000),
        (32, 192_000),
        (64, 44_100),
        (64, 96_000),
        (128, 48_000),
        (480, 48_000),
        (480, 44_100),
    ];

    /// A callback as a device calls it. The mixer plays nothing, so all but the tone is silence.
    struct Device {
        player: Player,
        frames: usize,
        rate: u32,
    }

    fn device(channels: u16, (frames, rate): (usize, u32)) -> (Device, Arc<Shared>, Waits) {
        let (_, mixer) = jq_engine::engine(EngineConfig::new(rate, usize::from(channels.max(2))));
        let shared = Arc::new(Shared::default());
        let lent = Lent { mixer: Some(mixer), home: Home::default() };
        let waits = shared.pilot.waits.clone();
        let player = Player::new(lent, shared.clone(), channels, rate);
        (Device { player, frames, rate }, shared, waits)
    }

    impl Device {
        fn frames_in(&self, ms: usize) -> usize {
            self.rate as usize * ms / 1000
        }

        /// What `channel` (from 0) plays in the next `ms`; all others are silent.
        fn heard(&mut self, ms: usize, channel: usize) -> Vec<f32> {
            let channels = self.player.channels;
            let count = self.frames_in(ms);
            let mut heard = Vec::with_capacity(count);
            let mut data = vec![0.0f32; self.frames * channels];
            while heard.len() < count {
                let data = &mut data[..self.frames.min(count - heard.len()) * channels];
                data.fill(9.0);
                self.player.fill(data);
                for frame in data.chunks_exact(channels) {
                    assert!(frame.iter().enumerate().all(|(i, s)| i == channel || *s == 0.0));
                    heard.push(frame[channel]);
                }
            }
            heard
        }

        /// The next 10 ms, in which the tone goes from one channel to another.
        fn moves(&mut self) {
            let mut data = vec![0.0f32; self.frames * self.player.channels];
            (0..self.frames_in(10).div_ceil(self.frames)).for_each(|_| self.player.fill(&mut data));
        }

        /// No step is larger than that of a sine of this amplitude and frequency.
        fn is_smooth(&self, samples: &[f32], amplitude: f32, frequency: f32) -> bool {
            let most = amplitude * std::f32::consts::TAU * frequency / self.rate as f32 + amplitude / 200.0;
            samples.windows(2).all(|pair| (pair[1] - pair[0]).abs() <= most)
        }
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
    }

    fn tone(channel: usize, frequency: f32, level_db: impl Into<Option<f64>>) -> Option<ToneOut> {
        Some(ToneOut { channel, frequency, level_db: level_db.into() })
    }

    #[test]
    fn the_callback_plays_the_tone_on_its_channel_and_fades_it() {
        for how in DEVICES {
            let (mut device, shared, _) = device(8, how);
            assert_eq!(peak(&device.heard(100, 7)), 0.0);
            shared.pilot.set(tone(8, 2_563.0, -20.0));
            let begins = device.heard(1000, 7);
            assert!(shared.pilot.sounds() && device.is_smooth(&begins, 0.1, 2_563.0), "{how:?}");
            let (first, fade) = (device.frames_in(1), device.frames_in(6));
            assert!((peak(&begins) - 0.1).abs() < 1e-3 && peak(&begins[..first]) < 0.03, "{how:?}");
            assert!(peak(&begins[fade..fade + first]) > 0.09, "it is at its level after 5 ms: {how:?}");
            let turns = begins.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
            assert!((2_562..=2_564).contains(&turns), "{turns} {how:?}");
            // Another level, then silence, in which the channel stays its own.
            shared.pilot.set(tone(8, 2_563.0, -6.0));
            let louder = device.heard(100, 7);
            assert!(device.is_smooth(&louder, 0.5012, 2_563.0), "{how:?}");
            assert!((peak(&louder) - 0.5012).abs() < 5e-3, "{how:?}");
            shared.pilot.set(tone(8, 2_563.0, None));
            let ends = device.heard(100, 7);
            assert!(device.is_smooth(&ends, 0.5012, 2_563.0) && !shared.pilot.sounds(), "{how:?}");
            assert_eq!(peak(&ends[fade..]), 0.0, "{how:?}");
        }
    }

    #[test]
    fn another_channel_or_frequency_is_faded_over_to() {
        for how in DEVICES {
            let (mut device, shared, _) = device(4, how);
            shared.pilot.set(tone(3, 2_563.0, -20.0));
            device.heard(50, 2);
            shared.pilot.set(tone(3, 3_229.0, -20.0));
            let other = device.heard(1000, 2);
            assert!(device.is_smooth(&other, 0.1, 3_229.0), "{how:?}");
            let turns = other.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
            assert!((3_180..=3_230).contains(&turns), "{turns} {how:?}");
            shared.pilot.set(tone(1, 3_229.0, -20.0));
            device.moves();
            assert!(peak(&device.heard(50, 0)) > 0.09, "{how:?}");
            // One that the device does not have plays nowhere.
            shared.pilot.set(tone(9, 3_229.0, -20.0));
            device.moves();
            assert_eq!(peak(&device.heard(50, 0)), 0.0, "{how:?}");
            assert!(!shared.pilot.sounds());
            // And from there back to one that it has.
            shared.pilot.set(tone(2, 3_229.0, -20.0));
            let back = device.heard(50, 1);
            assert!(peak(&back) > 0.09 && device.is_smooth(&back, 0.1, 3_229.0), "{how:?}");
            shared.pilot.set(None);
            device.moves();
            assert_eq!(peak(&device.heard(50, 1)), 0.0, "{how:?}");
        }
    }

    /// Switched off, it leaves its channel to the mixer.
    #[test]
    fn a_channel_is_given_back() {
        for (frames, rate) in DEVICES {
            let (mut device, shared, _) = device(2, (frames, rate));
            let (mut controller, mixer) = jq_engine::engine(EngineConfig::new(rate, 2));
            let sound = vec![0.5; rate as usize * 2];
            let buffer = jq_engine::AudioBuffer::from_interleaved_stereo(rate, sound);
            controller.play(jq_engine::VoiceParams::new(Arc::new(buffer))).unwrap();
            device.player.lent.mixer = Some(mixer);
            shared.pilot.set(tone(2, 2_563.0, -20.0));
            let mut data = vec![0.0f32; frames * 2];
            let mut play = |ms: usize| {
                (0..rate as usize * ms / 1000 / frames).for_each(|_| device.player.fill(&mut data));
                data[data.len() - 2..].to_vec()
            };
            play(100);
            shared.pilot.set(None);
            let last = play(50);
            assert!(last[1] != 0.0 && last[0] == last[1], "{last:?} {frames} {rate}");
        }
    }

    #[test]
    fn the_tone_stops_while_the_show_thread_stands_still_but_not_while_that_waits() {
        for how in [(32, 48_000), (480, 48_000), (128, 44_100)] {
            let (mut device, shared, waits) = device(2, how);
            let begun = device.frames_in(10);
            shared.pilot.set(tone(2, 2_563.0, -20.0));
            // Signs come, if irregularly.
            for _ in 0..5 {
                assert!(peak(&device.heard(1900, 1)[begun..]) > 0.09);
                shared.pilot.give_sign();
            }
            assert!(peak(&device.heard(2000, 1)[begun..]) > 0.09);
            let stops = device.heard(100, 1);
            assert!(device.is_smooth(&stops, 0.1, 2_563.0));
            assert!(peak(&device.heard(100, 1)) == 0.0 && !shared.pilot.sounds());
            shared.pilot.give_sign();
            assert!(peak(&device.heard(100, 1)) > 0.09 && shared.pilot.sounds());

            let waiting = waits.begin();
            let late = device.frames_in(27_000);
            assert!(peak(&device.heard(29_000, 1)[late..]) > 0.09);
            device.heard(2_000, 1);
            assert_eq!(peak(&device.heard(100, 1)), 0.0, "no driver takes so long");
            drop(waiting);
            // Back from the driver it gives a sign.
            shared.pilot.give_sign();
            assert!(peak(&device.heard(1000, 1)) > 0.09);
        }
        assert!(Span::from_secs(2) == crate::output::HANGS);
    }

    #[test]
    fn it_takes_the_place_of_what_the_mixer_plays_there() {
        let (Device { player, .. }, shared, _) = device(2, (480, RATE));
        let (mut controller, mixer) = jq_engine::engine(EngineConfig::new(RATE, 2));
        let buffer = jq_engine::AudioBuffer::from_interleaved_stereo(RATE, vec![0.5; 96_000]);
        // (Straight to the channels, as a preview.)
        controller.play(jq_engine::VoiceParams::new(Arc::new(buffer))).unwrap();
        let mut player = Player { lent: Lent { mixer: Some(mixer), home: Home::default() }, ..player };
        shared.pilot.set(tone(2, 2_563.0, None));
        let mut data = vec![0.0f32; 9_600];
        player.fill(&mut data);
        assert!(data.as_chunks::<2>().0.iter().all(|frame| frame[1] == 0.0) && data[9_000] != 0.0);
        // Integers as well, beside the noise that keeps a device awake.
        shared.keep_alive.store(1e-4f32.to_bits(), Ordering::Relaxed);
        shared.pilot.set(tone(2, 2_563.0, 0.0));
        let mut data = vec![0i16; 9_600];
        player.fill(&mut data);
        assert!(data.as_chunks::<2>().0.iter().map(|frame| frame[1]).max().unwrap() > 32_700);
    }

    #[test]
    fn a_mono_device_can_have_it_too() {
        for how in DEVICES {
            let (mut device, shared, _) = device(1, how);
            shared.pilot.set(tone(1, 2_563.0, -20.0));
            let heard = device.heard(100, 0);
            assert!((peak(&heard) - 0.1).abs() < 1e-3 && device.is_smooth(&heard, 0.1, 2_563.0), "{how:?}");
        }
    }
}
