//! The capture thread's part: what picks the routes' channels out of a device's buffers and hands them to the engines.
//!
//! [`Feed::push`] runs in a device's callback, so it neither allocates nor frees, locks or panics: lines come to it over
//! a queue and go back over another one, to be freed by the control end ([`Lines`]).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cpal::{FromSample, Sample};
use jq_engine::InputWriter;
use rtrb::{Consumer, Producer, RingBuffer};

use super::{Channels, RouteId};
use crate::watch::{DEFAULT_CHANGED, INPUT_DENIED, Pulse, failure_code, is_denied};

/// Lines a feed can have: more than an engine and one for previews have input slots.
const MAX_LINES: usize = 128;
/// Changes on their way to the callback.
const COMMANDS: usize = 64;

/// Two channels of the source on their way into one engine.
struct Line {
    id: RouteId,
    /// From 0.
    left: usize,
    right: usize,
    writer: InputWriter,
}

enum Command {
    /// In place of the one with the same id.
    Set(Line),
    Remove(RouteId),
}

/// What the callback tells the supervisor; atomics only.
#[derive(Default)]
pub(crate) struct InputPulse {
    pub(crate) pulse: Arc<Pulse>,
    /// Most frames that came at once since the last look.
    largest: AtomicU32,
    /// Callbacks with more frames than `limit` since then.
    over: AtomicU32,
    limit: AtomicU32,
    /// Something else than digital silence came in.
    sound: AtomicBool,
    pub(crate) xruns: AtomicU32,
}

impl InputPulse {
    /// A stream's error callback, some call it on the audio thread. What it does not know shows as a stall, if it ends
    /// the stream at all.
    pub(crate) fn error(&self, err: &cpal::Error) {
        let code = match err.kind() {
            cpal::ErrorKind::Xrun => {
                self.xruns.fetch_add(1, Ordering::Relaxed);
                return;
            }
            cpal::ErrorKind::DeviceChanged => DEFAULT_CHANGED,
            _ if is_denied(err) => INPUT_DENIED,
            kind => failure_code(kind),
        };
        if code != 0 {
            self.pulse.failure.store(code, Ordering::Relaxed);
        }
    }

    /// Whether anything but digital silence came in since the last call.
    pub(crate) fn take_sound(&self) -> bool {
        self.sound.swap(false, Ordering::Relaxed)
    }
}

/// The callback's end.
pub(crate) struct Feed {
    pulse: Arc<InputPulse>,
    lines: Vec<Line>,
    commands: Consumer<Command>,
    given_up: Producer<Line>,
}

/// The supervisor's end.
pub(crate) struct Lines {
    pub(crate) pulse: Arc<InputPulse>,
    commands: Producer<Command>,
    given_up: Consumer<Line>,
    /// What did not fit yet.
    waiting: VecDeque<Command>,
}

pub(crate) fn feed() -> (Feed, Lines) {
    let pulse = Arc::new(InputPulse::default());
    let (to_feed, commands) = RingBuffer::new(COMMANDS);
    let (given_up, from_feed) = RingBuffer::new(COMMANDS);
    let feed = Feed { pulse: pulse.clone(), lines: Vec::with_capacity(MAX_LINES), commands, given_up };
    (feed, Lines { pulse, commands: to_feed, given_up: from_feed, waiting: VecDeque::new() })
}

impl Feed {
    pub(crate) fn pulse(&self) -> Arc<InputPulse> {
        self.pulse.clone()
    }

    /// Takes a buffer of interleaved samples with `channels` channels as it comes from the source.
    pub(crate) fn push<T>(&mut self, data: &[T], channels: usize)
    where
        T: Sample + PartialEq,
        f32: FromSample<T>,
    {
        let channels = channels.max(1);
        let frames = u32::try_from(data.len() / channels).unwrap_or(u32::MAX);
        if frames == 0 {
            return;
        }
        let pulse = &self.pulse;
        pulse.pulse.beats.fetch_add(1, Ordering::Relaxed);
        pulse.largest.fetch_max(frames, Ordering::Relaxed);
        if frames > pulse.limit.load(Ordering::Relaxed) {
            pulse.over.fetch_add(1, Ordering::Relaxed);
        }
        if !pulse.sound.load(Ordering::Relaxed) && data.iter().any(|&s| s != T::EQUILIBRIUM) {
            pulse.sound.store(true, Ordering::Relaxed);
        }
        self.take_commands();
        for line in &mut self.lines {
            line.writer.push_frames(picked(data, channels, line.left, line.right));
        }
    }

    fn take_commands(&mut self) {
        // Each gives up one line at most, so it waits until that has a place.
        while self.given_up.slots() > 0 {
            let Ok(command) = self.commands.pop() else { return };
            let id = match &command {
                Command::Set(line) => line.id,
                Command::Remove(id) => *id,
            };
            let there = self.lines.iter().position(|l| l.id == id);
            let old = match (command, there) {
                (Command::Set(line), Some(i)) => {
                    self.lines.get_mut(i).map(|old| std::mem::replace(old, line))
                }
                (Command::Set(line), None) if self.lines.len() < self.lines.capacity() => {
                    self.lines.push(line);
                    None
                }
                (Command::Set(line), None) => Some(line),
                (Command::Remove(_), there) => there.map(|i| self.lines.swap_remove(i)),
            };
            if let Some(old) = old {
                // (There is a place, see above.)
                if let Err(rtrb::PushError::Full(old)) = self.given_up.push(old) {
                    std::mem::forget(old);
                }
            }
        }
    }
}

/// The two channels (from 0) of interleaved samples as stereo frames.
fn picked<T>(
    data: &[T],
    channels: usize,
    left: usize,
    right: usize,
) -> impl ExactSizeIterator<Item = [f32; 2]>
where
    T: Sample,
    f32: FromSample<T>,
{
    data.chunks_exact(channels).map(move |frame| [sample(frame, left), sample(frame, right)])
}

/// A channel (from 0) of a frame; one that the source does not have is silent.
fn sample<T>(frame: &[T], channel: usize) -> f32
where
    T: Copy,
    f32: FromSample<T>,
{
    frame.get(channel).map_or(0.0, |&s| f32::from_sample_(s))
}

impl Lines {
    pub(crate) fn set(&mut self, id: RouteId, channels: Channels, writer: InputWriter) {
        let index = |channel: u16| usize::from(channel).checked_sub(1).unwrap_or(usize::MAX);
        let line = Line { id, left: index(channels.left), right: index(channels.right), writer };
        self.waiting.push_back(Command::Set(line));
        self.flush();
    }

    pub(crate) fn remove(&mut self, id: RouteId) {
        self.waiting.push_back(Command::Remove(id));
        self.flush();
    }

    /// Hands over what waits and frees what came back.
    pub(crate) fn flush(&mut self) {
        while self.given_up.pop().is_ok() {}
        while let Some(command) = self.waiting.pop_front() {
            if let Err(rtrb::PushError::Full(command)) = self.commands.push(command) {
                self.waiting.push_front(command);
                break;
            }
        }
    }
}

/// Callbacks measured before the packet size is taken as known. More than one, as the first may differ.
const FIRST_CALLBACKS: u64 = 3;
/// How often the packet size is checked after that.
const WINDOW: Duration = Duration::from_secs(1);
/// For so many windows in a row packets have to be small before less is held in reserve.
const SMALL_WINDOWS: u32 = 10;

/// How many frames the source delivers at once, measured. What hosts say beforehand is a wish at best, and it may
/// change while a stream runs (PipeWire, a driver's control panel).
#[derive(Default)]
pub(crate) struct Packets {
    /// 0 until it is known.
    packet: u32,
    window: Option<(Instant, u64)>,
    small: u32,
}

impl Packets {
    /// The packet size if it is now known, or not what it was: larger ones come regularly, or none half as large has come
    /// for a while. A single late burst is the reserve's business.
    pub(crate) fn news(&mut self, pulse: &InputPulse, now: Instant) -> Option<usize> {
        let beats = pulse.pulse.beats.load(Ordering::Relaxed);
        if self.packet == 0 {
            return (beats >= FIRST_CALLBACKS).then(|| self.settle(pulse, beats, now));
        }
        let (since, before) = *self.window.get_or_insert((now, beats));
        if now.duration_since(since) < WINDOW {
            return None;
        }
        self.window = Some((now, beats));
        let over = pulse.over.swap(0, Ordering::Relaxed);
        let largest = pulse.largest.load(Ordering::Relaxed);
        if over >= 2 && u64::from(over) * 10 > beats.saturating_sub(before) {
            return Some(self.settle(pulse, beats, now));
        }
        pulse.largest.store(0, Ordering::Relaxed);
        self.small = if largest > 0 && largest <= self.packet / 2 { self.small + 1 } else { 0 };
        if self.small < SMALL_WINDOWS {
            return None;
        }
        pulse.largest.fetch_max(largest, Ordering::Relaxed);
        Some(self.settle(pulse, beats, now))
    }

    fn settle(&mut self, pulse: &InputPulse, beats: u64, now: Instant) -> usize {
        self.packet = pulse.largest.swap(0, Ordering::Relaxed).max(1);
        // Resampled streams (PipeWire) vary by a frame or so.
        pulse.limit.store(self.packet.saturating_add(self.packet / 8), Ordering::Relaxed);
        pulse.over.store(0, Ordering::Relaxed);
        (self.window, self.small) = (Some((now, beats)), 0);
        self.packet as usize
    }
}

#[cfg(test)]
mod tests {
    use cpal::I24;
    use jq_engine::{InputReader, InputSettings, input_queue};

    use super::*;

    fn writer() -> (InputWriter, InputReader) {
        input_queue(InputSettings::new(48_000, 4))
    }

    fn pick<T: Sample>(data: &[T], channels: usize, left: usize, right: usize) -> Vec<[f32; 2]>
    where
        f32: FromSample<T>,
    {
        picked(data, channels, left, right).collect()
    }

    #[test]
    fn channels_are_picked_and_those_that_do_not_exist_are_silent() {
        let data = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6];
        assert_eq!(pick(&data, 3, 0, 2), [[0.1, 0.3], [0.4, 0.6]]);
        assert_eq!(pick(&data, 3, 1, 1), [[0.2, 0.2], [0.5, 0.5]]);
        assert_eq!(pick(&data, 3, 2, 3), [[0.3, 0.0], [0.6, 0.0]]);
        assert_eq!(pick(&data, 3, usize::MAX, 0), [[0.0, 0.1], [0.0, 0.4]]);
        // A frame that is cut off is left out.
        assert_eq!(pick(&data, 4, 0, 1), [[0.1, 0.2]]);
    }

    #[test]
    fn every_format_is_converted_to_full_scale() {
        let half = [[0.5, -0.5]];
        assert_eq!(pick(&[0.5f64, -0.5], 2, 0, 1), half);
        assert_eq!(pick(&[1i8 << 6, -1 << 6], 2, 0, 1), half);
        assert_eq!(pick(&[1i16 << 14, -1 << 14], 2, 0, 1), half);
        assert_eq!(pick(&[1i32 << 30, -1 << 30], 2, 0, 1), half);
        assert_eq!(pick(&[192u8, 64], 2, 0, 1), half);
        assert_eq!(pick(&[49_152u16, 16_384], 2, 0, 1), half);
        let i24 = |v| I24::new(v).unwrap();
        assert_eq!(pick(&[i24(1 << 22), i24(-1 << 22)], 2, 0, 1), half);
    }

    #[test]
    fn lines_come_and_go_while_the_callback_runs() {
        let (mut feed, mut lines) = feed();
        let data = [0.0f32; 8];
        let (first, _first) = writer();
        lines.set(1, Channels::STEREO, first);
        lines.set(2, Channels::mono(2), writer().0);
        feed.push(&data, 2);
        assert_eq!(
            feed.lines.iter().map(|l| (l.id, l.left, l.right)).collect::<Vec<_>>(),
            [(1, 0, 1), (2, 1, 1)]
        );
        // A new one in place of the old, which goes back to be freed.
        let (second, _second) = writer();
        lines.set(1, Channels::mono(0), second);
        feed.push(&data, 2);
        assert_eq!((feed.lines.len(), feed.lines[0].left), (2, usize::MAX));
        assert_eq!(lines.given_up.slots(), 1);
        lines.remove(1);
        lines.remove(7);
        feed.push(&data, 2);
        assert_eq!(feed.lines.iter().map(|l| l.id).collect::<Vec<_>>(), [2]);
        lines.flush();
        assert_eq!(lines.given_up.slots(), 0);
    }

    #[test]
    fn changes_wait_while_the_callback_stands_still() {
        let (mut feed, mut lines) = feed();
        for id in 0..200 {
            lines.set(id, Channels::STEREO, writer().0);
        }
        assert_eq!(lines.waiting.len(), 200 - COMMANDS);
        for _ in 0..8 {
            feed.push(&[0.0f32; 2], 2);
            lines.flush();
        }
        assert!(lines.waiting.is_empty());
        // More than there is room for are given back, never allocated for.
        assert_eq!(feed.lines.len(), MAX_LINES);
        assert_eq!(feed.lines.capacity(), MAX_LINES);
        for id in 0..200 {
            lines.remove(id);
        }
        for _ in 0..8 {
            feed.push(&[0.0f32; 2], 2);
            lines.flush();
        }
        assert!(feed.lines.is_empty());
    }

    #[test]
    fn errors_that_end_the_stream_are_marked_and_xruns_counted() {
        let pulse = InputPulse::default();
        let failure = || pulse.pulse.failure.swap(0, Ordering::Relaxed);
        pulse.error(&cpal::ErrorKind::Xrun.into());
        pulse.error(&cpal::ErrorKind::BackendError.into());
        assert_eq!((failure(), pulse.xruns.load(Ordering::Relaxed)), (0, 1));
        pulse.error(&cpal::ErrorKind::DeviceNotAvailable.into());
        assert_eq!(failure(), 1);
        pulse.error(&cpal::ErrorKind::DeviceChanged.into());
        assert_eq!(failure(), DEFAULT_CHANGED);
        pulse.error(&cpal::ErrorKind::PermissionDenied.into());
        assert_eq!(failure(), INPUT_DENIED);
    }

    /// Pushes a second of packets and tells what the measurement says then.
    fn second(
        feed: &mut Feed,
        packets: &mut Packets,
        now: &mut Instant,
        sizes: impl Iterator<Item = usize>,
    ) -> Option<usize> {
        for frames in sizes {
            feed.push(&vec![0.0f32; frames * 2], 2);
        }
        *now += WINDOW;
        packets.news(&feed.pulse(), *now)
    }

    #[test]
    fn the_packet_size_is_measured_and_followed() {
        let (mut feed, _lines) = feed();
        let (mut packets, mut now) = (Packets::default(), Instant::now());
        assert_eq!(second(&mut feed, &mut packets, &mut now, [480].into_iter()), None);
        assert_eq!(second(&mut feed, &mut packets, &mut now, [470, 480].into_iter()), Some(480));
        // About as long, and a single burst: the reserve is there for that.
        let around = |i: usize| 478 + i % 5;
        assert_eq!(second(&mut feed, &mut packets, &mut now, (0..100).map(around)), None);
        let burst = (0..100).map(|i| if i == 50 { 1920 } else { 480 });
        assert_eq!(second(&mut feed, &mut packets, &mut now, burst), None);
        // Larger from now on.
        assert_eq!(second(&mut feed, &mut packets, &mut now, (0..50).map(|_| 960)), Some(960));
        // Smaller: only once that has lasted.
        for _ in 1..SMALL_WINDOWS {
            assert_eq!(second(&mut feed, &mut packets, &mut now, (0..200).map(|_| 240)), None);
        }
        assert_eq!(second(&mut feed, &mut packets, &mut now, (0..200).map(|_| 240)), Some(240));
    }
}
