//! The pilot tone: a sine on a channel of its own, by which a changeover unit or another computer notices that the output
//! is silent.
//!
//! It is made in the output's callback, in place of whatever the mixer has on that channel, so it stops with the audio. It
//! also stops when the show thread stands still, which has to give a sign again and again ([`Told::give_sign`]): not at
//! once, as cues play on over a short hold-up and a changeover unit would switch, and only much later while the thread
//! waits for a driver.

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use super::patience::Waits;
use super::{HANGS, HANGS_WAITING};

/// The way to its level and back to silence.
const FADE: Duration = Duration::from_millis(5);

/// A pilot tone as it is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneOut {
    /// 1-based.
    pub channel: usize,
    /// In Hz.
    pub frequency: f32,
    /// Peak in dBFS; `None`: the channel is kept free for it, but silent.
    pub level_db: Option<f64>,
}

/// What the show thread tells the callback, and the other way round.
#[derive(Default)]
pub(super) struct Told {
    /// From 1; 0: there is no tone.
    channel: AtomicU32,
    /// These as the bits of an `f32`.
    frequency: AtomicU32,
    gain: AtomicU32,
    signs: AtomicU32,
    pub(super) waits: Waits,
    sounds: AtomicBool,
    /// There was no sign for too long.
    hangs: AtomicBool,
}

impl Told {
    /// `waits`: of the thread that gives the signs.
    pub(super) fn of(waits: Waits) -> Self {
        Self { waits, ..Self::default() }
    }

    pub(super) fn set(&self, tone: Option<ToneOut>) {
        if let Some(tone) = tone {
            let gain = tone.level_db.map_or(0.0, |db| 10f64.powf(db / 20.0).min(1.0) as f32);
            self.frequency.store(tone.frequency.to_bits(), Ordering::Relaxed);
            self.gain.store(gain.to_bits(), Ordering::Relaxed);
        }
        let channel = tone.map_or(0, |tone| u32::try_from(tone.channel).unwrap_or(u32::MAX));
        self.channel.store(channel, Ordering::Relaxed);
    }

    /// The show thread moves.
    pub(super) fn give_sign(&self) {
        // (Whoever sees it sees what was set before.)
        self.signs.fetch_add(1, Ordering::Release);
    }

    pub(super) fn sounds(&self) -> bool {
        self.sounds.load(Ordering::Relaxed)
    }

    /// The callback has stopped the tone, as the show thread stands still, and has seen no sign since.
    pub(super) fn hangs(&self) -> bool {
        self.hangs.load(Ordering::Relaxed)
    }

    /// No callback runs any more.
    pub(super) fn over(&self) {
        self.sounds.store(false, Ordering::Relaxed);
    }
}

/// The callback's end.
pub(super) struct Pilot {
    told: Arc<super::Shared>,
    rate: f64,
    fade: f32,
    /// The channel (from 1; 0: none) and frequency that sound; others are taken once these are silent.
    channel: u32,
    frequency: f32,
    /// In turns.
    phase: f64,
    gain: f32,
    /// Another one is wanted.
    changes: bool,
    target: f32,
    /// What the gain moves by with each frame until it is there; the same all the way, however short the callbacks are.
    step: f32,
    signs: u32,
    /// Frames since the last sign.
    still: u64,
}

impl Pilot {
    pub(super) fn new(told: Arc<super::Shared>, rate: u32) -> Self {
        let signs = told.pilot.signs.load(Ordering::Relaxed);
        let fade = (FADE.as_secs_f64() * f64::from(rate)) as f32;
        Self {
            told,
            rate: f64::from(rate.max(1)),
            fade: fade.max(1.0),
            channel: 0,
            frequency: 0.0,
            phase: 0.0,
            gain: 0.0,
            changes: false,
            target: 0.0,
            step: 0.0,
            signs,
            still: 0,
        }
    }

    /// Looks what is wanted, once for each callback of `frames`.
    pub(super) fn begin(&mut self, frames: usize) {
        let told = &self.told.pilot;
        let signs = told.signs.load(Ordering::Acquire);
        self.still = if signs == self.signs { self.still.saturating_add(frames as u64) } else { 0 };
        self.signs = signs;
        let limit = if told.waits.is_waiting() { HANGS_WAITING } else { HANGS };
        let hangs = self.still as f64 > limit.as_secs_f64() * self.rate;
        told.hangs.store(hangs, Ordering::Relaxed);
        let bits = |of: &AtomicU32| f32::from_bits(of.load(Ordering::Relaxed));
        let (channel, frequency) = (told.channel.load(Ordering::Relaxed), bits(&told.frequency));
        self.changes = channel != self.channel || frequency != self.frequency;
        if self.changes && self.gain == 0.0 {
            (self.channel, self.frequency, self.phase, self.changes) = (channel, frequency, 0.0, false);
        }
        let target = if hangs || self.changes || channel == 0 { 0.0 } else { bits(&told.gain) };
        if target != self.target {
            (self.target, self.step) = (target, (target - self.gain).abs() / self.fade);
        }
    }

    /// Puts the tone in its place in `frames`, interleaved with `channels` channels.
    pub(super) fn play(&mut self, frames: &mut [f32], channels: usize) {
        let place = (self.channel as usize).wrapping_sub(1);
        let is_there = place < channels;
        if is_there {
            let turn = f64::from(self.frequency) / self.rate;
            for frame in frames.chunks_exact_mut(channels) {
                self.gain = if self.gain < self.target {
                    (self.gain + self.step).min(self.target)
                } else {
                    (self.gain - self.step).max(self.target)
                };
                if let Some(sample) = frame.get_mut(place) {
                    *sample = (self.phase * TAU).sin() as f32 * self.gain;
                }
                self.phase = (self.phase + turn).fract();
            }
        } else {
            self.gain = 0.0;
        }
        self.told.pilot.sounds.store(is_there && self.gain > 0.0 && self.target > 0.0, Ordering::Relaxed);
    }
}
