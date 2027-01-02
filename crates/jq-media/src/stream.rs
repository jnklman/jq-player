//! Piecewise decoding: [`StreamDecoder`] reads a file in order (or from a
//! seek position) as stereo at a target rate, and [`open_stream`] runs a
//! reader thread that keeps the chunks of a streamed buffer loaded.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::AudioBuffer;
use jq_engine::stream::{CHUNK_FRAMES, GRACE, Retired, Route, StreamData};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::errors::{Error as SymError, SeekErrorKind};
use symphonia::core::formats::well_known::{FORMAT_ID_ISOMP4, FORMAT_ID_OGG};
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::units::{Time, TimeBase};

use crate::{MediaError, open_format, push_stereo, stated_secs};

/// Chunks kept loaded ahead of a playing position (about 14 s at 48 kHz),
/// so a slow or busy disk has time to catch up. Along a route: the chunks
/// that this many chunks' worth of cue frames read.
const AHEAD: usize = 10;
/// Most chunks wanted ahead along one route. Short pieces scattered over the
/// file can touch a chunk each; this bounds the memory and the reading such
/// a route asks for (the most urgent come first, so it only shortens how far
/// ahead a dense route is loaded).
const ROUTE_CHUNKS: usize = 4 * (AHEAD + 1);
/// Most pieces looked at ahead along one route, so a route of countless tiny
/// pieces costs the reader a bounded walk.
const ROUTE_LEGS: usize = 4096;
/// How often the reader looks at the playing positions while a voice plays
/// and everything wanted is loaded. With no voice it sleeps until the
/// control thread changes something.
const FOLLOW: Duration = Duration::from_millis(10);
/// How long a chunk that failed to decode is left alone, so a broken spot
/// neither spins nor holds up the chunks other voices need.
const ERROR_PAUSE: Duration = Duration::from_millis(500);
/// How long a chunk that is no longer wanted stays loaded. A jump crossfades
/// from the old position, whose chunk the voice still reads for the length
/// of the fade; unloading it at once would cut the tail short.
const EVICT_DELAY: Duration = Duration::from_secs(3);
/// Longest stream the chunk table is sized for, in seconds. A bogus header
/// duration must not allocate an absurd table; the reader finds the real end.
const MAX_STREAM_SECS: f64 = 48.0 * 3600.0;
/// Resampler input chunk (frames).
const RESAMPLE_CHUNK: usize = 1024;
/// Source frames a resampled seek starts early, so the resampler has its
/// history (half its sinc length and then some) once the target comes.
const RESAMPLE_MARGIN: usize = 256;
/// Source frames decoded and dropped before a seek target (about 0.2 s).
/// A lossy decoder (MP3, AAC) starts cold after a seek: its first frames
/// lack the overlap with the frame before and, for MP3, the bit reservoir,
/// and come out wrong. Decoding from the target directly would
/// click where the chunk meets the one before.
const SEEK_PREROLL: usize = 9216;

/// Decodes a file in order as stereo at `target_rate`, with seeking.
pub struct StreamDecoder {
    path: PathBuf,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    source_rate: u32,
    target_rate: u32,
    duration: Option<f64>,
    /// Source frames before the sound that the container counts as sound (Opus' pre-skip).
    lead_in: usize,
    /// What is left of them to drop when read from the start.
    skip_input: usize,
    resampler: Option<Async<f32>>,
    /// A decoded packet with all its channels, reused between packets.
    packet: Vec<f32>,
    /// Stereo source frames waiting for the resampler.
    input: Vec<f32>,
    /// Stereo output frames ready to hand out, from `out_pos` on.
    output: Vec<f32>,
    out_pos: usize,
    /// Source frame a seek continues at, until the first packet reaching it
    /// is decoded; the frames before it are dropped.
    seek_to: Option<usize>,
    /// Source frame whose packets are the first to be decoded, where the
    /// container could only be sought to an earlier one (see `seek`).
    decode_from: Option<usize>,
    /// Output frames to drop: the resampler's delay.
    skip_output: usize,
    /// Output frames to drop after the delay: a resampled seek starts early.
    skip_lead: usize,
    /// Source frames fed and output frames produced since the last (re)start,
    /// so the flush at the end yields exactly the resampled length.
    fed: usize,
    produced: usize,
    /// No more packets; `flushed` once the resampler is drained too.
    ended: bool,
    flushed: bool,
}

impl StreamDecoder {
    /// Opens `path`; `target_rate` `None` keeps the file's own rate.
    pub fn open(path: &Path, target_rate: Option<u32>) -> Result<Self, MediaError> {
        let format = open_format(path)?;
        let no_track = || MediaError::NoAudioTrack { path: path.to_owned() };
        let track = format.default_track(TrackType::Audio).ok_or_else(no_track)?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(no_track)?;
        let stated_rate = params.sample_rate.ok_or_else(no_track)?;
        let decoder = crate::make_decoder(path, params)?;
        // What the codec's own header says, not the container: MP4 has no
        // room for a rate above 65535 Hz and names half of it, or none.
        let source_rate = decoder.codec_params().sample_rate.unwrap_or(stated_rate);
        // An MP4 file in fragments, as streams are recorded in, says 0.
        let unstated = |secs: &f64| *secs == 0.0 && format.format_info().format == FORMAT_ID_ISOMP4;
        // The Ogg reader counts Opus' pre-skip, what the encoder put before the sound, as sound.
        let is_opus = params.codec == CODEC_ID_OPUS && format.format_info().format == FORMAT_ID_OGG;
        let lead_in = track.delay.filter(|_| is_opus).unwrap_or(0) as usize;
        let duration = stated_secs(track)
            .filter(|secs| !unstated(secs))
            .map(|secs| (secs - lead_in as f64 / source_rate as f64).max(0.0));
        let (track_id, time_base) = (track.id, track.time_base);
        let target_rate = target_rate.unwrap_or(source_rate);
        let mut d = Self {
            path: path.to_owned(),
            format,
            decoder,
            track_id,
            time_base,
            source_rate,
            target_rate,
            duration,
            lead_in,
            skip_input: lead_in,
            resampler: None,
            packet: Vec::new(),
            input: Vec::new(),
            output: Vec::new(),
            out_pos: 0,
            seek_to: None,
            decode_from: None,
            skip_output: 0,
            skip_lead: 0,
            fed: 0,
            produced: 0,
            ended: false,
            flushed: false,
        };
        if source_rate != target_rate {
            let params = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
                .oversampling_factor(256)
                .interpolation(SincInterpolationType::Quadratic);
            let ratio = target_rate as f64 / source_rate as f64;
            let resampler = Async::<f32>::new_sinc(ratio, 1.1, &params, RESAMPLE_CHUNK, 2, FixedAsync::Input)
                .map_err(|e| resample_err(path, e))?;
            d.skip_output = resampler.output_delay();
            d.resampler = Some(resampler);
        }
        Ok(d)
    }

    /// Length from the file header in seconds, if it states one.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    pub(crate) fn target_rate(&self) -> u32 {
        self.target_rate
    }

    /// Output frames the length in the file header comes to.
    fn stated_frames(&self) -> Option<usize> {
        let secs = self.duration.filter(|s| s.is_finite() && *s > 0.0)?;
        // Rounded: the seconds stand for a whole number of source frames.
        let source = (secs.min(MAX_STREAM_SECS) * self.source_rate as f64).round() as usize;
        Some(self.output_frames(source))
    }

    /// Output frames that `source` source frames give, started ones counted.
    /// In integers: a length in floating point is often a hair above the
    /// whole number and would be rounded up by one.
    fn output_frames(&self, source: usize) -> usize {
        (source as u128 * self.target_rate as u128).div_ceil(self.source_rate as u128) as usize
    }

    /// Appends up to `frames` stereo frames to `out`; fewer only at the end.
    pub fn read(&mut self, out: &mut Vec<f32>, frames: usize) -> Result<usize, MediaError> {
        while (self.output.len() - self.out_pos) / 2 < frames && !self.flushed {
            self.fill()?;
        }
        let take = ((self.output.len() - self.out_pos) / 2).min(frames);
        out.extend_from_slice(&self.output[self.out_pos..self.out_pos + take * 2]);
        self.out_pos += take * 2;
        if self.out_pos >= self.output.len() / 2 {
            self.output.drain(..self.out_pos);
            self.out_pos = 0;
        }
        Ok(take)
    }

    /// Continues at output frame `frame` (at the target rate), with the same
    /// samples decoding from the start would give there.
    pub fn seek(&mut self, frame: usize) -> Result<(), MediaError> {
        let (source_frame, lead) = self.seek_point(frame);
        let from = source_frame.saturating_sub(SEEK_PREROLL);
        let in_container = (from + if from > 0 { self.lead_in } else { 0 }) as f64;
        let time = Time::try_from_secs_f64(in_container / self.source_rate as f64).unwrap_or(Time::ZERO);
        self.decode_from = None;
        let mut sought = self.seek_container(time);
        if matches!(sought, Err(SymError::SeekError(SeekErrorKind::OutOfRange)))
            && let Some(common) = self.common_end().filter(|&common| common < time)
        {
            // A picture, cover or list of chapters that ends before the sound:
            // symphonia seeks all tracks of a file or none. So it goes where
            // all have something, and what lies between is read past.
            sought = self.seek_container(common).or_else(|_| self.seek_container(Time::ZERO));
            self.decode_from = Some(from);
        }
        sought.map_err(|source| MediaError::Decode { path: self.path.clone(), source })?;
        self.decoder.reset();
        self.seek_to = Some(source_frame);
        self.skip_input = 0;
        self.input.clear();
        self.output.clear();
        self.out_pos = 0;
        (self.fed, self.produced, self.ended, self.flushed) = (0, 0, false, false);
        if let Some(r) = &mut self.resampler {
            r.reset();
            self.skip_output = r.output_delay();
        }
        self.skip_lead = lead;
        Ok(())
    }

    fn seek_container(&mut self, time: Time) -> Result<(), SymError> {
        let to = SeekTo::Time { time, track_id: Some(self.track_id) };
        self.format.seek(SeekMode::Accurate, to).map(|_| ())
    }

    /// Shortly before the end of the first track of the file to end.
    fn common_end(&self) -> Option<Time> {
        let ends = self.format.tracks().iter().filter_map(stated_secs);
        Time::try_from_secs_f64((ends.reduce(f64::min)? - 0.001).max(0.0))
    }

    /// Where to restart decoding for output frame `frame`: the source frame
    /// and the output frames to drop from there. With resampling, that is a
    /// source frame a little earlier on which the two sample grids meet, so
    /// the resampler continues in phase and with its history filled; starting
    /// right at `frame` would shift what follows by a fraction of a sample
    /// and click where it meets the chunk before.
    fn seek_point(&self, frame: usize) -> (usize, usize) {
        if self.resampler.is_none() {
            return (frame, 0);
        }
        let common = gcd(self.source_rate, self.target_rate);
        let source_period = (self.source_rate / common) as usize;
        let output_period = (self.target_rate / common) as usize;
        let source = (frame as u128 * self.source_rate as u128 / self.target_rate as u128) as usize;
        let periods = source.saturating_sub(RESAMPLE_MARGIN) / source_period;
        (periods * source_period, frame - periods * output_period)
    }

    /// A timestamp of the track in source frames from where the sound begins.
    fn ts_frames(&self, ts: i64) -> i64 {
        let tick_secs = self
            .time_base
            .map_or(1.0 / self.source_rate as f64, |tb| tb.numer.get() as f64 / tb.denom.get() as f64);
        (ts as f64 * tick_secs * self.source_rate as f64).round() as i64 - self.lead_in as i64
    }

    /// Decodes the next packet (or flushes at the end).
    fn fill(&mut self) -> Result<(), MediaError> {
        if self.ended {
            self.resample(true)?;
            self.flushed = true;
            return Ok(());
        }
        let decode_err = |source| MediaError::Decode { path: self.path.clone(), source };
        let packet = match self.format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => {
                self.ended = true;
                return Ok(());
            }
            // Some formats signal the end of the stream with an EOF error.
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.ended = true;
                return Ok(());
            }
            Err(e) => return Err(decode_err(e)),
        };
        if packet.track_id != self.track_id {
            return Ok(());
        }
        if let Some(from) = self.decode_from {
            if self.ts_frames(packet.pts.get().saturating_add_unsigned(packet.dur.get())) <= from as i64 {
                return Ok(());
            }
            self.decode_from = None;
        }
        let channels = match self.decoder.decode(&packet) {
            Ok(buf) => {
                self.packet.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut self.packet);
                buf.spec().channels().count().max(1)
            }
            // A corrupt packet is skipped, like every common player does. An
            // I/O error is one too: the packet ended before its contents did
            // (the file itself was read by `next_packet`).
            Err(SymError::DecodeError(_) | SymError::IoError(_)) => return Ok(()),
            Err(e) => return Err(decode_err(e)),
        };
        // Float files can hold NaN and infinite samples. One would spread in
        // the resampler and spoil the loudness of everything after it.
        for sample in &mut self.packet {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
        let frames = self.packet.len() / channels;
        // Placed by its own timestamp, not by where the seek landed: a
        // decoder may put out nothing for the first packets after a reset
        // (Vorbis does, with gapless trimming). The timestamp is that of the
        // packet before the decoder trimmed the encoder delay off its start
        // (an MP3's first packet stands at minus the delay, its frames left
        // begin at 0).
        let skip = match self.seek_to {
            Some(target) => {
                let at = self.ts_frames(packet.pts.get().saturating_add_unsigned(packet.trim_start.get()));
                let skip = (target as i64).saturating_sub(at).clamp(0, frames as i64) as usize;
                if skip < frames {
                    self.seek_to = None;
                }
                skip
            }
            None => {
                let skip = self.skip_input.min(frames);
                self.skip_input -= skip;
                skip
            }
        };
        self.fed += frames - skip;
        let source = &self.packet[skip * channels..frames * channels];
        if self.resampler.is_some() {
            push_stereo(&mut self.input, source, channels);
            self.resample(false)
        } else {
            push_stereo(&mut self.output, source, channels);
            Ok(())
        }
    }

    /// Runs the resampler over the waiting input; with `last`, also over the
    /// rest and its delay, until the output has the resampled length.
    fn resample(&mut self, last: bool) -> Result<(), MediaError> {
        let wanted = self.output_frames(self.fed);
        let Some(r) = self.resampler.as_mut() else { return Ok(()) };
        loop {
            let need = r.input_frames_next();
            let have = self.input.len() / 2;
            if have < need && !(last && self.produced < wanted) {
                return Ok(());
            }
            let partial = (have < need).then_some(have);
            self.input.resize(self.input.len().max(need * 2), 0.0);
            let out_max = r.output_frames_max();
            let start = self.output.len();
            self.output.resize(start + out_max * 2, 0.0);
            let input = InterleavedSlice::new(&self.input[..], 2, self.input.len() / 2)
                .map_err(|e| resample_err(&self.path, e))?;
            let mut output = InterleavedSlice::new_mut(&mut self.output[start..], 2, out_max)
                .map_err(|e| resample_err(&self.path, e))?;
            let indexing = Indexing {
                input_offset: 0,
                output_offset: 0,
                partial_len: partial,
                active_channels_mask: None,
            };
            let (used, written) = r
                .process_into_buffer(&input, &mut output, Some(&indexing))
                .map_err(|e| resample_err(&self.path, e))?;
            self.output.truncate(start + written * 2);
            let delay = self.skip_output.min(written);
            self.output.drain(start..start + delay * 2);
            self.skip_output -= delay;
            self.produced += written - delay;
            let lead = self.skip_lead.min(written - delay);
            self.output.drain(start..start + lead * 2);
            self.skip_lead -= lead;
            self.input.drain(..used.min(have) * 2);
            if partial.is_some() {
                self.input.clear();
            }
            if last && self.produced >= wanted {
                // The flush overshoots by up to one chunk.
                let excess = self.produced - wanted;
                self.output.truncate(self.output.len().saturating_sub(excess * 2).max(start));
                self.produced = wanted;
                return Ok(());
            }
        }
    }
}

fn resample_err(path: &Path, e: impl std::fmt::Display) -> MediaError {
    MediaError::Resample { path: path.to_owned(), message: e.to_string() }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// Opens `path` as a streamed buffer at `target_rate`: a reader thread loads
/// the chunks that playback needs and drops the others. Needs a file whose
/// header states its length.
pub fn open_stream(path: &Path, target_rate: u32) -> Result<AudioBuffer, MediaError> {
    start(StreamDecoder::open(path, Some(target_rate))?)
}

/// [`open_stream`] in chunks of `chunk_frames` (a power of two) instead of
/// [`CHUNK_FRAMES`]: for tests, which stream short files over many chunks.
pub fn open_stream_in_chunks(
    path: &Path,
    target_rate: u32,
    chunk_frames: usize,
) -> Result<AudioBuffer, MediaError> {
    start_in_chunks(StreamDecoder::open(path, Some(target_rate))?, chunk_frames)
}

/// [`open_stream`] with the file opened already (and nothing read yet).
pub(crate) fn start(decoder: StreamDecoder) -> Result<AudioBuffer, MediaError> {
    start_in_chunks(decoder, CHUNK_FRAMES)
}

fn start_in_chunks(decoder: StreamDecoder, chunk_frames: usize) -> Result<AudioBuffer, MediaError> {
    let (path, target_rate) = (decoder.path.clone(), decoder.target_rate);
    let Some(frames) = decoder.stated_frames() else { return Err(MediaError::NoAudioTrack { path }) };
    let data = Arc::new(StreamData::with_chunk_frames(frames, chunk_frames));
    let reader_data = data.clone();
    let source = Source { stamp: stamp(&path), path: path.clone(), target_rate };
    std::thread::Builder::new()
        .name("jq-stream".into())
        .spawn(move || read_chunks(&reader_data, source, decoder))
        .map_err(|source| MediaError::Io { path, source })?;
    Ok(AudioBuffer::streamed(target_rate, data))
}

/// The file a stream reads, as it was when the stream was opened.
struct Source {
    path: PathBuf,
    target_rate: u32,
    stamp: Option<Stamp>,
}

impl Source {
    /// Opens the file again, unless it changed since: one buffer must not
    /// mix chunks of two different files. The media watcher reads a changed
    /// file anew anyway.
    fn reopen(&self) -> Result<StreamDecoder, MediaError> {
        if stamp(&self.path) != self.stamp {
            let source = std::io::Error::other("the file changed since it was read");
            return Err(MediaError::Io { path: self.path.clone(), source });
        }
        StreamDecoder::open(&self.path, Some(self.target_rate))
    }
}

/// Length and modification time of a file.
pub(crate) type Stamp = (u64, std::time::SystemTime);

/// The [`Stamp`] of `path`, if it can be read.
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The reader loop: load the most urgent missing chunk, drop unwanted ones,
/// free retired chunks after the grace period.
///
/// While no voice plays and nothing is left to load, the reader closes the
/// file and opens it again for the next chunk it needs. An open file cannot
/// be replaced on Windows (Explorer refuses to copy over it), and a loaded
/// cue would otherwise keep it open as long as the show is. In show mode the
/// media lock keeps the files from being changed instead.
fn read_chunks(data: &StreamData, source: Source, decoder: StreamDecoder) {
    let mut decoder = Some(decoder);
    let mut retired: VecDeque<(Instant, Retired)> = VecDeque::new();
    // Only this thread stores and evicts, so it knows what is loaded without
    // looking at every chunk of a long file.
    let mut loaded = BTreeSet::new();
    // Since when each loaded chunk is no longer wanted.
    let mut unwanted_since: HashMap<usize, Instant> = HashMap::new();
    // Chunks that failed to decode, and until when they are skipped.
    let mut failed: HashMap<usize, Instant> = HashMap::new();
    // Chunk the decoder would deliver next without seeking.
    let mut next = Some(0);
    let chunk_frames = data.chunk_frames();
    while !data.is_stopped() {
        let seen = data.changes();
        let now = Instant::now();
        while retired.front().is_some_and(|(at, _)| now.duration_since(*at) >= GRACE) {
            retired.pop_front();
        }
        failed.retain(|_, until| *until > now);
        let wanted = wanted_chunks(data);
        let wanted_set: HashSet<usize> = wanted.iter().copied().collect();
        unwanted_since.retain(|c, _| loaded.contains(c) && !wanted_set.contains(c));
        for &c in &loaded {
            if !wanted_set.contains(&c) {
                unwanted_since.entry(c).or_insert(now);
            }
        }
        let expired: Vec<usize> = unwanted_since
            .iter()
            .filter(|(_, since)| now.duration_since(**since) >= EVICT_DELAY)
            .map(|(&c, _)| c)
            .collect();
        for c in expired {
            unwanted_since.remove(&c);
            loaded.remove(&c);
            retired.extend(data.evict(c).map(|r| (now, r)));
        }
        let Some(&chunk) = wanted.iter().find(|c| !loaded.contains(*c) && !failed.contains_key(*c)) else {
            let timeout = if data.has_voices() {
                Some(FOLLOW)
            } else {
                decoder = None;
                // Only retired chunks to free and failed ones to retry come
                // due by themselves.
                let due = retired
                    .front()
                    .map(|(at, _)| *at + GRACE)
                    .into_iter()
                    .chain(failed.values().copied())
                    .chain(unwanted_since.values().map(|since| *since + EVICT_DELAY));
                due.min().map(|at| at.saturating_duration_since(now))
            };
            data.wait_for_change(seen, timeout);
            continue;
        };
        let mut samples = Vec::with_capacity(chunk_frames * 2);
        // A decoder that panics fails the chunk like any error: what it leaves
        // behind is dropped below.
        let result = catch_unwind(AssertUnwindSafe(|| {
            let decoder = match &mut decoder {
                Some(d) => d,
                None => {
                    // A freshly opened decoder stands at the start.
                    next = Some(0);
                    decoder.insert(source.reopen()?)
                }
            };
            if next != Some(chunk) {
                decoder.seek(chunk * chunk_frames)?;
            }
            decoder.read(&mut samples, chunk_frames)
        }));
        match result {
            Ok(Ok(frames)) => {
                if frames < chunk_frames {
                    // The real end of the file; the header may have guessed.
                    data.set_frames(chunk * chunk_frames + frames);
                }
                next = Some(chunk + 1);
                // An empty first chunk (a header with no audio after it) counts
                // as loaded: it stays wanted and would be read over and over.
                if frames > 0 || chunk == 0 {
                    samples.shrink_to_fit();
                    retired.extend(data.store(chunk, samples).map(|r| (now, r)));
                    loaded.insert(chunk);
                }
            }
            Ok(Err(_)) | Err(_) => {
                // Opened again for the next try: after a lost connection or
                // an unplugged drive the old file handle never works again.
                decoder = None;
                failed.insert(chunk, now + ERROR_PAUSE);
            }
        }
    }
}

/// Chunks to keep, most urgent first: around each playing position (ahead
/// of it, taking turns between the voices), the pinned loop regions, where
/// the next GO will start, then one chunk behind each position for short
/// jumps back.
///
/// A voice on an arrangement reports cue frames: ahead of it are the chunks
/// that [`AHEAD`] chunks' worth of cue frames read along its route (both
/// sides of each join's fade included, at most [`ROUTE_CHUNKS`] from at most
/// [`ROUTE_LEGS`] pieces), and behind
/// it the chunk before the one its position reads (after it, where the
/// file is read backwards).
fn wanted_chunks(data: &StreamData) -> Vec<usize> {
    let count = data.chunk_count();
    let last = data.frames().div_ceil(data.chunk_frames());
    let mut wanted = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |c: usize, wanted: &mut Vec<usize>| {
        if c < count && c < last.max(1) && seen.insert(c) {
            wanted.push(c);
        }
    };
    let followed = data.followed();
    let ahead: Vec<Vec<usize>> =
        followed.iter().map(|(p, route)| chunks_ahead(data, *p, route.as_deref())).collect();
    for step in 0..ahead.iter().map(Vec::len).max().unwrap_or(0) {
        for chunks in &ahead {
            if let Some(&c) = chunks.get(step) {
                add(c, &mut wanted);
            }
        }
    }
    for pin in data.pins() {
        for c in data.chunk_of(pin.start)..=data.chunk_of(pin.end.saturating_sub(1)).min(count) {
            add(c, &mut wanted);
        }
    }
    for hint in data.hints() {
        add(data.chunk_of(hint), &mut wanted);
        add(data.chunk_of(hint) + 1, &mut wanted);
    }
    for (p, route) in &followed {
        let (file, reversed) = match route {
            Some(route) => match route.reading_at(*p) {
                Some(reading) => (reading.first(), reading.reversed),
                None => continue,
            },
            None => (*p, false),
        };
        let chunk = data.chunk_of(file);
        if let Some(behind) = if reversed { chunk.checked_add(1) } else { chunk.checked_sub(1) } {
            add(behind, &mut wanted);
        }
    }
    wanted
}

/// The chunks a voice at `position` reads next, most urgent first: the
/// [`AHEAD`] chunks after its own, or along its route.
fn chunks_ahead(data: &StreamData, position: usize, route: Option<&Route>) -> Vec<usize> {
    let Some(route) = route else {
        let c = data.chunk_of(position);
        return (c..=c + AHEAD).collect();
    };
    let horizon = position..position.saturating_add(AHEAD * data.chunk_frames());
    let mut chunks = Vec::new();
    for reading in route.readings(horizon).take(ROUTE_LEGS) {
        let (first, last) = (data.chunk_of(reading.frames.start), data.chunk_of(reading.frames.end - 1));
        for i in 0..=last - first {
            let c = if reading.reversed { last - i } else { first + i };
            if !chunks.contains(&c) {
                if chunks.len() == ROUTE_CHUNKS {
                    return chunks;
                }
                chunks.push(c);
            }
        }
    }
    chunks
}

#[cfg(test)]
mod tests {
    use jq_engine::Piece;

    use super::*;

    const C: usize = 1024;

    /// A stream of 100 short chunks (no reader) and a voice in slot 0 at cue
    /// frame `at` of `pieces` arranged over it.
    fn voice_on(pieces: &[Piece], at: usize) -> Arc<StreamData> {
        let data = Arc::new(StreamData::with_chunk_frames(100 * C, C));
        data.set_hints(Vec::new());
        let source = Arc::new(AudioBuffer::streamed(48_000, data.clone()));
        let arranged = AudioBuffer::arranged(source, pieces);
        let slot = data.claim_slot(1).unwrap();
        data.set_route(slot, Some(arranged.arrangement().unwrap().route().clone()));
        data.report_position(slot, at);
        data
    }

    #[test]
    fn the_reader_follows_a_route_through_the_file() {
        // Scattered, back by 40 chunks with a fade that reads 200 frames
        // before the piece and 50 past the one before, then on.
        let pieces = [
            Piece::file(50 * C + 500, 2 * C),
            Piece::file(10 * C + 100, C / 2).with_fade(200, 50),
            Piece::file(80 * C, C),
        ];
        let data = voice_on(&pieces, 0);
        assert_eq!(wanted_chunks(&data), [50, 51, 52, 9, 10, 80, 49], "ahead in cue order, then one behind");
        // In the second piece: the first one is behind, only the rest ahead.
        data.report_position(0, 2 * C + 100);
        assert_eq!(wanted_chunks(&data), [10, 80, 9]);
        // In the last piece: the route ends.
        data.report_position(0, 3 * C);
        assert_eq!(wanted_chunks(&data), [80, 79]);
        data.report_position(0, 10 * C);
        assert_eq!(wanted_chunks(&data), Vec::<usize>::new(), "past the end nothing is wanted");
    }

    #[test]
    fn a_repeated_piece_is_wanted_once_and_silence_reads_nothing() {
        let x3 = [Piece::file(5 * C, C / 2); 3];
        let data = voice_on(&[x3[0], x3[1], x3[2], Piece::file(20 * C, C)], 0);
        assert_eq!(wanted_chunks(&data), [5, 20, 4]);

        // Silence longer than the look ahead: what follows it comes in time.
        let pieces = [Piece::file(5 * C, C), Piece::silence(20 * C), Piece::file(30 * C + 7, C)];
        let data = voice_on(&pieces, 0);
        assert_eq!(wanted_chunks(&data), [5, 4]);
        data.report_position(0, 12 * C);
        assert_eq!(wanted_chunks(&data), [30, 31], "in silence: ahead, nothing behind");
    }

    #[test]
    fn a_reversed_piece_is_loaded_from_its_end_down() {
        let pieces = [Piece::backwards(53 * C - 1, 3 * C), Piece::file(20 * C, C)];
        let data = voice_on(&pieces, 0);
        assert_eq!(wanted_chunks(&data), [52, 51, 50, 20, 53], "down to its start, then one behind");
        data.report_position(0, C + 10);
        assert_eq!(wanted_chunks(&data), [51, 50, 20, 52]);
    }

    #[test]
    fn a_dense_route_wants_a_bounded_number_of_chunks() {
        let pieces: Vec<Piece> = (0..99).map(|i| Piece::file(i * C, 10)).collect();
        let data = voice_on(&pieces, 0);
        assert_eq!(wanted_chunks(&data), (0..ROUTE_CHUNKS).collect::<Vec<_>>());
    }

    #[test]
    fn voices_with_and_without_a_route_take_turns() {
        let data = voice_on(&[Piece::file(60 * C, 3 * C), Piece::file(90 * C, C)], 0);
        let plain = data.claim_slot(2).unwrap();
        data.report_position(plain, 20 * C + 3);
        data.set_pins(plain, std::iter::once(40 * C..40 * C + 10).collect());
        let wanted = wanted_chunks(&data);
        assert_eq!(wanted[..9], [60, 20, 61, 21, 62, 22, 90, 23, 24]);
        assert_eq!(wanted[9..], [25, 26, 27, 28, 29, 30, 40, 59, 19], "the rest, pins, then behind");
        // The route goes with the slot.
        data.release_slot(1);
        let slot = data.claim_slot(3).unwrap();
        data.report_position(slot, 70 * C);
        assert_eq!(wanted_chunks(&data)[..4], [70, 20, 71, 21], "a new voice without a route plays the file");
    }

    #[test]
    fn a_decoder_that_panics_only_fails_the_chunk_once() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formats/pcm16.wav");
        let whole = crate::decode_file(&path, 44_100).unwrap();
        let mut decoder = StreamDecoder::open(&path, None).unwrap();
        // Out of range: the first read panics.
        decoder.out_pos = 2;
        let buf = start(decoder).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !buf.is_ready_at(0) {
            assert!(Instant::now() < deadline, "the chunk was not read again");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(buf.frame(1000), whole.frame(1000));
    }
}
