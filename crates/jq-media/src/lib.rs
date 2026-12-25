//! Decoding of media files into engine buffers.
//!
//! Files are converted to stereo and resampled to the device rate. Normal
//! files are decoded completely into RAM, so GO never touches the disk; long
//! ones are streamed in chunks (see [`stream`]).

pub mod loudness;
mod mpeg;
mod opus;
pub mod peaks;
pub mod stream;
mod wav64;
mod wav_mpeg;

use std::fs::File;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use jq_engine::AudioBuffer;
use jq_i18n::Detail;
use symphonia::core::codecs::audio::well_known::*;
use symphonia::core::codecs::audio::{AudioCodecId, AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

#[derive(Debug)]
pub enum MediaError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Decode {
        path: PathBuf,
        source: SymError,
    },
    NoAudioTrack {
        path: PathBuf,
    },
    /// Audio in a format jq-media knows by name but cannot decode.
    UnsupportedCodec {
        path: PathBuf,
        codec: &'static str,
    },
    /// A MIDI file: notes, no sound.
    Midi {
        path: PathBuf,
    },
    Resample {
        path: PathBuf,
        message: String,
    },
    /// Work given up on request (see [`peaks::Peaks::build`]).
    Cancelled,
}

impl MediaError {
    /// What went wrong, without the path (the UI words it).
    pub fn reason(&self) -> Detail {
        match self {
            Self::Io { source, .. } => Detail::text(source.to_string()),
            Self::Decode { source, .. } => describe(source),
            Self::NoAudioTrack { .. } => Detail::MediaNoAudioTrack,
            Self::UnsupportedCodec { codec, .. } => {
                Detail::MediaUnsupportedCodec { codec: codec.to_string() }
            }
            Self::Midi { .. } => Detail::MediaMidi,
            Self::Resample { message, .. } => Detail::MediaResampleFailed { message: message.clone() },
            Self::Cancelled => Detail::MediaCancelled,
        }
    }

    /// What went wrong with which file (the UI words it).
    pub fn detail(&self) -> Detail {
        match self.path() {
            Some(path) => {
                Detail::MediaFile { path: path.display().to_string(), reason: Box::new(self.reason()) }
            }
            None => self.reason(),
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Self::Io { path, .. }
            | Self::Decode { path, .. }
            | Self::NoAudioTrack { path }
            | Self::UnsupportedCodec { path, .. }
            | Self::Midi { path }
            | Self::Resample { path, .. } => Some(path),
            Self::Cancelled => None,
        }
    }
}

/// For logs; the UI words [`MediaError::detail`].
impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail())
    }
}

impl std::error::Error for MediaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Decode { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A decoder error in a few words; its own (English) text adds nothing a
/// user could act on.
fn describe(error: &SymError) -> Detail {
    match error {
        SymError::IoError(e) => Detail::MediaReadError { error: e.to_string() },
        SymError::Unsupported(_) => Detail::MediaUnsupported,
        SymError::DecodeError(_) => Detail::MediaCorrupt,
        SymError::SeekError(_) => Detail::MediaSeekFailed,
        SymError::LimitError(_) => Detail::MediaTooLarge,
        _ => Detail::MediaDecodeError,
    }
}

/// Files at least this long (seconds) are streamed instead of decoded into
/// RAM (about 23 MB per minute at 48 kHz). Shorter ones stay completely in
/// memory, where any jump is instant and the disk plays no part.
pub const STREAM_AFTER: f64 = 30.0;

/// Longest stretch (seconds) [`decode_file`] reserves memory for in advance.
const MAX_RESERVE_SECS: f64 = 600.0;

/// Sample rates read. A header naming another one is damaged; taken at its
/// word, it would size the resampler's buffers (up to gigabytes).
const RATES: RangeInclusive<u32> = 100..=3_072_000;

/// Most samples (frames × channels) per packet a header may announce; the
/// decoders reserve that much. Real files stay far below.
const MAX_PACKET_SAMPLES: u64 = 1 << 24;

/// Loads `path` for playback at `target_rate`: long files as a stream,
/// others completely into RAM.
pub fn load(path: &Path, target_rate: u32) -> Result<AudioBuffer, MediaError> {
    let decoder = stream::StreamDecoder::open(path, Some(target_rate))?;
    match decoder.duration() {
        Some(secs) if secs >= STREAM_AFTER => stream::start(decoder),
        _ => decode_all(decoder),
    }
}

/// Like [`load`], but also streams shorter files, so only the parts playback starts with are held in memory (two chunks
/// each, [`START_FRAMES`]) and opening one takes no decoding. A file that is no longer than that is decoded.
pub fn load_start(path: &Path, target_rate: u32) -> Result<AudioBuffer, MediaError> {
    let decoder = stream::StreamDecoder::open(path, Some(target_rate))?;
    match decoder.duration() {
        Some(secs) if secs * target_rate as f64 > START_FRAMES as f64 => stream::start(decoder),
        _ => decode_all(decoder),
    }
}

/// Frames a stream holds at most for each position it is to start from: its chunk and the next one.
pub const START_FRAMES: usize = 2 * jq_engine::stream::CHUNK_FRAMES;

/// Decodes `path` completely and returns a stereo buffer at `target_rate`.
pub fn decode_file(path: &Path, target_rate: u32) -> Result<AudioBuffer, MediaError> {
    decode_all(stream::StreamDecoder::open(path, Some(target_rate))?)
}

fn decode_all(mut decoder: stream::StreamDecoder) -> Result<AudioBuffer, MediaError> {
    let target_rate = decoder.target_rate();
    // Reserved up front and trimmed at the end: grown by doubling, the
    // buffer could hold up to twice the memory it needs.
    // A header that claims an absurd length must not reserve it all.
    let estimate = decoder
        .duration()
        .map_or(0, |secs| (secs.min(MAX_RESERVE_SECS) * target_rate as f64) as usize + 1024);
    let mut samples = Vec::with_capacity(estimate * 2);
    while decoder.read(&mut samples, 1 << 16)? > 0 {}
    samples.shrink_to_fit();
    Ok(AudioBuffer::from_interleaved_stereo(target_rate, samples))
}

/// Overview of a file for drawing its waveform.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Waveform {
    /// Seconds.
    pub duration: f64,
    /// Peak level (0…1, all channels) of each of the equally long slices.
    pub peaks: Vec<f32>,
}

/// Longest stretch [`waveform_range`] decodes, in seconds.
pub(crate) const RANGE_MAX_SECS: f64 = 120.0;

/// Like [`Peaks::overview`](peaks::Peaks::overview) for `from`–`to` seconds of the file only (at most
/// [`RANGE_MAX_SECS`]), from every frame instead of blocks: the detail of a
/// zoomed-in view. `duration` is the stretch covered, shorter where the file
/// ends before `to`.
pub fn waveform_range(path: &Path, from: f64, to: f64, buckets: usize) -> Result<Waveform, MediaError> {
    let mut decoder = stream::StreamDecoder::open(path, None)?;
    let rate = decoder.target_rate() as f64;
    let from = from.max(0.0);
    let frames = ((to.min(from + RANGE_MAX_SECS) - from).max(0.0) * rate).round() as usize;
    decoder.seek((from * rate).round() as usize)?;
    let mut samples = Vec::new();
    while samples.len() < frames * 2 {
        let want = (frames - samples.len() / 2).min(1 << 16);
        if decoder.read(&mut samples, want)? == 0 {
            break;
        }
    }
    samples.truncate(frames * 2);
    Ok(Waveform { duration: (samples.len() / 2) as f64 / rate, peaks: peaks(&samples, 2, buckets) })
}

fn peaks(samples: &[f32], channels: usize, buckets: usize) -> Vec<f32> {
    let frames = samples.len() / channels;
    if frames == 0 || buckets == 0 {
        return Vec::new();
    }
    let buckets = buckets.min(frames);
    (0..buckets)
        .map(|b| {
            let (from, to) = (b * frames / buckets, (b + 1) * frames / buckets);
            samples[from * channels..to * channels].iter().fold(0.0f32, |m, s| m.max(s.abs())).min(1.0)
        })
        .collect()
}

/// Opens `path` with the container reader symphonia picks for it. Of the
/// files symphonia refuses, a WAV file holding MPEG audio is read as the
/// MPEG stream in its `data` chunk (see [`wav_mpeg`]), and RF64, BW64 and
/// Wave64 files by jq-media's own reader (see [`wav64`]). MPEG audio without
/// a length in its header is measured (see [`mpeg`]).
pub(crate) fn open_format(path: &Path) -> Result<Box<dyn FormatReader>, MediaError> {
    let io_err = |source| MediaError::Io { path: path.to_owned(), source };
    let decode_err = |source| MediaError::Decode { path: path.to_owned(), source };
    let probe = |source: Box<dyn MediaSource>, ext: Option<&str>| {
        let mut hint = Hint::new();
        if let Some(ext) = ext {
            hint.with_extension(ext);
        }
        let mss = MediaSourceStream::new(source, Default::default());
        symphonia::default::get_probe().probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
    };
    let ext = path.extension().and_then(|e| e.to_str());
    let open = || Ok(Box::new(File::open(path)?) as Box<dyn MediaSource>);
    match probe(open().map_err(io_err)?, ext) {
        Err(refused @ SymError::Unsupported(_)) => {
            if let Some(data) = wav_mpeg::mpeg_data(path).map_err(io_err)? {
                let format = probe(Box::new(data), Some("mp3")).map_err(decode_err)?;
                let open = || match wav_mpeg::mpeg_data(path)? {
                    Some(data) => Ok(Box::new(data) as Box<dyn MediaSource>),
                    None => Err(std::io::Error::other("the file changed while it was opened")),
                };
                return mpeg::with_length(path, format, open, |source| probe(source, Some("mp3")))
                    .map_err(decode_err);
            }
            match wav64::open(path).map_err(io_err)? {
                Some(reader) => Ok(Box::new(reader)),
                None => Err(recognize(path).map_err(io_err)?.unwrap_or_else(|| decode_err(refused))),
            }
        }
        result => {
            let format = result.map_err(decode_err)?;
            mpeg::with_length(path, format, open, |source| probe(source, ext)).map_err(decode_err)
        }
    }
}

/// symphonia's decoders and the ones jq-media adds (Opus).
pub(crate) fn codecs() -> &'static CodecRegistry {
    static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<opus::OpusDecoder>();
        registry
    });
    &CODECS
}

/// A decoder for `params` of the file `path`. A codec symphonia knows but
/// cannot decode is named in the error; numbers no real file has are refused
/// (see [`RATES`] and [`MAX_PACKET_SAMPLES`]).
pub(crate) fn make_decoder(
    path: &Path,
    params: &AudioCodecParameters,
) -> Result<Box<dyn AudioDecoder>, MediaError> {
    let channels = params.channels.as_ref().map_or(1, |c| c.count()) as u64;
    let packet_samples = params.max_frames_per_packet.unwrap_or(0).saturating_mul(channels);
    if params.sample_rate.is_some_and(|rate| !RATES.contains(&rate)) || packet_samples > MAX_PACKET_SAMPLES {
        let source = SymError::DecodeError("implausible sample rate or packet size");
        return Err(MediaError::Decode { path: path.to_owned(), source });
    }
    codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|source| {
        match (&source, codec_name(params.codec)) {
            (SymError::Unsupported(_), Some(codec)) => {
                MediaError::UnsupportedCodec { path: path.to_owned(), codec }
            }
            _ => MediaError::Decode { path: path.to_owned(), source },
        }
    })
}

/// The name of a codec jq-media cannot decode, as operators know it.
fn codec_name(codec: AudioCodecId) -> Option<&'static str> {
    Some(match codec {
        // symphonia decodes AAC-LC in mono or stereo; it refuses the rest.
        CODEC_ID_AAC => "HE-AAC or surround AAC",
        CODEC_ID_AC3 => "AC-3 (Dolby Digital)",
        CODEC_ID_EAC3 => "E-AC-3 (Dolby Digital Plus)",
        CODEC_ID_AC4 => "AC-4",
        CODEC_ID_TRUEHD => "Dolby TrueHD",
        CODEC_ID_DCA => "DTS",
        CODEC_ID_WMA => "WMA",
        CODEC_ID_WAVPACK => "WavPack",
        CODEC_ID_MONKEYS_AUDIO => "Monkey's Audio",
        CODEC_ID_TTA => "TTA",
        CODEC_ID_MUSEPACK => "Musepack",
        CODEC_ID_SPEEX => "Speex",
        CODEC_ID_ATRAC1 | CODEC_ID_ATRAC3 | CODEC_ID_ATRAC3PLUS | CODEC_ID_ATRAC9 => "ATRAC",
        CODEC_ID_COOK | CODEC_ID_SIPR | CODEC_ID_RA10 | CODEC_ID_RA20 | CODEC_ID_RALF => "RealAudio",
        _ => return None,
    })
}

/// The error for a file no reader takes, if its first bytes tell what it
/// is: a format met in practice that jq-media cannot read.
fn recognize(path: &Path) -> std::io::Result<Option<MediaError>> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let n = File::open(path)?.read(&mut head)?;
    let head = &head[..n];
    // Windows Media (ASF): WMA, or a WMV video.
    const ASF: [u8; 16] =
        [0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c];
    if head.starts_with(b"MThd") {
        return Ok(Some(MediaError::Midi { path: path.to_owned() }));
    }
    let codec = if head == ASF {
        "WMA"
    } else if head.starts_with(&[0x0b, 0x77]) {
        "AC-3 (Dolby Digital)"
    } else if head.starts_with(&[0x7f, 0xfe, 0x80, 0x01]) {
        "DTS"
    } else if head.starts_with(b"wvpk") {
        "WavPack"
    } else if head.starts_with(b"MAC ") {
        "Monkey's Audio"
    } else {
        return Ok(None);
    };
    Ok(Some(MediaError::UnsupportedCodec { path: path.to_owned(), codec }))
}

/// Reads the duration in seconds from the file header without decoding.
/// `None` if the container does not state it. Fails if the audio cannot
/// be decoded, so a file is refused when it is added, not when it plays.
pub fn probe_duration(path: &Path) -> Result<Option<f64>, MediaError> {
    let format = open_format(path)?;
    let no_track = || MediaError::NoAudioTrack { path: path.to_owned() };
    let track = format.default_track(TrackType::Audio).ok_or_else(no_track)?;
    make_decoder(path, track.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(no_track)?)?;
    Ok(stated_secs(track))
}

/// Length of `track` in seconds, if the container states it.
pub(crate) fn stated_secs(track: &Track) -> Option<f64> {
    let from_duration = track.time_base.zip(track.duration).and_then(|(tb, d)| tb.calc_duration(d));
    let from_frames = || {
        let rate = track.codec_params.as_ref()?.audio()?.sample_rate?;
        Some(track.num_frames? as f64 / rate as f64)
    };
    from_duration.map(|t| t.as_secs_f64()).or_else(from_frames)
}

/// Appends `samples` (interleaved, `channels` per frame) to `out` as stereo:
/// mono is duplicated to both sides; more than two channels keep the first two.
pub(crate) fn push_stereo(out: &mut Vec<f32>, samples: &[f32], channels: usize) {
    match channels {
        2 => out.extend_from_slice(samples),
        1 => out.extend(samples.iter().flat_map(|&s| [s, s])),
        n => out.extend(samples.chunks_exact(n).flat_map(|f| [f[0], f[1]])),
    }
}

#[cfg(test)]
mod tests {
    use rubato::audioadapter_buffers::direct::InterleavedSlice;
    use rubato::{
        Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };

    use super::*;

    #[test]
    fn peaks_cover_every_frame() {
        // Stereo, 6 frames; the loudest sample of each half wins.
        let samples = [0.1, -0.2, 0.3, 0.0, -0.9, 0.1, 0.0, 0.0, 0.5, -0.6, 0.2, 0.2];
        assert_eq!(peaks(&samples, 2, 2), [0.9, 0.6]);
        assert_eq!(peaks(&samples, 2, 100).len(), 6, "never more buckets than frames");
        assert!(peaks(&[], 2, 10).is_empty());
        assert_eq!(peaks(&[2.0, -3.0], 1, 1), [1.0], "clipped to full scale");
    }

    #[test]
    fn waveform_range_shows_the_stretch_in_detail() {
        let dir = test_dir("range");
        let path = dir.join("steps.wav");
        // 1 s at 1000 Hz: quiet, then loud from 0.5 s on.
        let mono: Vec<i16> = (0..1000).map(|i| if i < 500 { 1000 } else { 16_000 }).collect();
        write_test_wav(&path, 1000, 1, &mono);
        let range = waveform_range(&path, 0.4, 0.6, 4).unwrap();
        assert!((range.duration - 0.2).abs() < 1e-9, "{}", range.duration);
        assert!(range.peaks[..2].iter().all(|&peak| peak < 0.05), "{:?}", range.peaks);
        assert!(range.peaks[2..].iter().all(|&peak| peak > 0.45), "{:?}", range.peaks);
        let tail = waveform_range(&path, 0.9, 2.0, 10).unwrap();
        assert!((tail.duration - 0.1).abs() < 1e-9, "ends with the file: {}", tail.duration);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stored_peaks_give_the_overview_of_the_samples() {
        let dir = test_dir("peaks");
        let path = dir.join("tone.wav");
        let left_right: Vec<i16> =
            tone(10_000).iter().enumerate().map(|(i, &s)| if i % 2 == 0 { s } else { s / 3 }).collect();
        write_test_wav(&path, 8_000, 2, &left_right);
        let built = peaks::Peaks::build(&path, &|| true).unwrap();
        assert_eq!(
            (built.rate, built.frames, built.blocks.len()),
            (8_000, 5_000, 5_000usize.div_ceil(peaks::BLOCK))
        );
        let samples = decode_file(&path, 8_000).unwrap().samples().to_vec();
        for buckets in [1, 7, 19, 20, 100] {
            let overview = built.overview(buckets);
            assert!((overview.duration - 0.625).abs() < 1e-9);
            // Per block of the samples, as before peaks were kept.
            let blocks: Vec<f32> = samples
                .chunks(peaks::BLOCK * 2)
                .map(|block| block.iter().fold(0.0f32, |max, sample| max.max(sample.abs())))
                .collect();
            let expected = peaks(&blocks, 1, buckets);
            assert_eq!(overview.peaks.len(), expected.len(), "{buckets} buckets");
            for (got, want) in overview.peaks.iter().zip(&expected) {
                assert!((got - want).abs() < 1e-4, "{buckets} buckets: {got} vs {want}");
            }
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stored_peaks_serve_ranges_down_to_a_block() {
        let dir = test_dir("peaks-range");
        let path = dir.join("steps.wav");
        // 4 s at 1024 Hz: quiet, then loud from 2 s on (a block boundary).
        let mono: Vec<i16> = (0..4096).map(|i| if i < 2048 { 1000 } else { 16_000 }).collect();
        write_test_wav(&path, 1024, 1, &mono);
        let built = peaks::Peaks::build(&path, &|| true).unwrap();
        assert!(built.range(0.0, 1.0, 10).is_none(), "finer than a block: decode");
        let range = built.range(0.0, 4.0, 4).unwrap();
        assert!((range.duration - 4.0).abs() < 1e-9);
        assert!(range.peaks[..2].iter().all(|&peak| peak < 0.05), "{:?}", range.peaks);
        assert!(range.peaks[2..].iter().all(|&peak| peak > 0.45), "{:?}", range.peaks);
        // Past the end: as dense as asked for, over what is there.
        let tail = built.range(3.0, 7.0, 4).unwrap();
        assert!((tail.duration - 1.0).abs() < 1e-9, "{}", tail.duration);
        assert_eq!(tail.peaks.len(), 1);
        assert!(built.range(9.0, 13.0, 4).unwrap().peaks.is_empty());
        assert!(matches!(peaks::Peaks::build(&path, &|| false), Err(MediaError::Cancelled)));
        std::fs::remove_dir_all(dir).ok();
    }

    fn to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
        let mut out = vec![9.0];
        push_stereo(&mut out, samples, channels);
        out.split_off(1)
    }

    #[test]
    fn mono_is_duplicated() {
        assert_eq!(to_stereo(&[0.1, 0.2], 1), [0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn surround_keeps_front_pair() {
        assert_eq!(to_stereo(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 3), [1.0, 2.0, 4.0, 5.0]);
    }

    /// Whole-clip resampling as a reference for the streaming resampler.
    fn resample_stereo(samples: &[f32], from: u32, to: u32) -> Result<Vec<f32>, String> {
        let frames = samples.len() / 2;
        let params = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
            .oversampling_factor(256)
            .interpolation(SincInterpolationType::Quadratic);
        let ratio = to as f64 / from as f64;
        let mut resampler = Async::<f32>::new_sinc(ratio, 1.1, &params, 1024, 2, FixedAsync::Input)
            .map_err(|e| e.to_string())?;
        let input = InterleavedSlice::new(samples, 2, frames).map_err(|e| e.to_string())?;
        let out = resampler.process_all(&input, frames, None).map_err(|e| e.to_string())?;
        Ok(out.take_data())
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-media-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn long_files_are_streamed_and_short_ones_decoded() {
        let dir = test_dir("load");
        let (short, long) = (dir.join("short.wav"), dir.join("long.wav"));
        // At 1000 Hz mono both stay small on disk.
        write_test_wav(&short, 1000, 1, &tone(29_000));
        write_test_wav(&long, 1000, 1, &tone(STREAM_AFTER as usize * 1000 + 1000));

        let decoded = load(&short, 1000).unwrap();
        assert!(decoded.stream().is_none(), "{decoded:?}");
        assert_eq!(decoded.frames(), 29_000);
        assert_eq!(decoded.samples().len(), 29_000 * 2, "stereo");

        let streamed = load(&long, 1000).unwrap();
        assert!(streamed.stream().is_some(), "{streamed:?}");
        assert_eq!(streamed.frames(), 31_000);
        assert!(streamed.samples().is_empty(), "nothing decoded into RAM");
        drop((decoded, streamed));

        // For the start only, a file is streamed unless it is no longer than that.
        let longer = dir.join("longer.wav");
        write_test_wav(&longer, 8000, 1, &tone(START_FRAMES + 1000));
        assert!(load_start(&longer, 8000).unwrap().stream().is_some());
        assert!(load_start(&short, 1000).unwrap().stream().is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn errors_name_the_file_and_what_went_wrong() {
        use std::error::Error;
        let dir = test_dir("errors");
        let missing = dir.join("missing.wav");
        let error = load(&missing, 48_000).unwrap_err();
        assert!(matches!(error, MediaError::Io { .. }) && error.source().is_some());
        let shown = missing.display().to_string();
        assert!(matches!(error.detail(), Detail::MediaFile { path, .. } if path == shown));

        let text = dir.join("notes.wav");
        std::fs::write(&text, "no audio in here, just some words to fill a header or two").unwrap();
        let error = load(&text, 48_000).unwrap_err();
        assert_eq!(error.reason(), Detail::MediaUnsupported, "without the path");
        let path = text.display().to_string();
        assert_eq!(error.detail(), Detail::MediaFile { path, reason: Box::new(Detail::MediaUnsupported) });

        let midi = dir.join("song.mid");
        std::fs::write(&midi, b"MThd\x00\x00\x00\x06\x00\x01\x00\x01\x01\xe0").unwrap();
        assert_eq!(load(&midi, 48_000).unwrap_err().reason(), Detail::MediaMidi);

        assert_eq!(MediaError::Cancelled.detail(), Detail::MediaCancelled);
        assert!(MediaError::Cancelled.source().is_none());
        let resample = MediaError::Resample { path: text.clone(), message: "ratio".into() };
        assert_eq!(resample.reason(), Detail::MediaResampleFailed { message: "ratio".into() });
        std::fs::remove_dir_all(dir).ok();
    }

    /// `frames` mono frames of a sine with a slow ramp on it.
    fn tone(frames: usize) -> Vec<i16> {
        (0..frames).map(|i| ((i as f32 * 0.0627).sin() * 12_000.0 + (i % 997) as f32) as i16).collect()
    }

    #[test]
    fn streamed_resampling_matches_whole_clip_resampling() {
        let dir = test_dir("resample");
        let path = dir.join("tone.wav");
        let mono = tone(30_000);
        write_test_wav(&path, 44_100, 1, &mono);
        let stereo: Vec<f32> = mono.iter().flat_map(|&s| [s as f32 / 32_768.0; 2]).collect();
        let reference = resample_stereo(&stereo, 44_100, 48_000).unwrap();

        let buf = decode_file(&path, 48_000).unwrap();
        // rubato rounds the expected length up, so allow one frame either way.
        assert!(
            buf.frames().abs_diff(reference.len() / 2) <= 1,
            "{} vs {}",
            buf.frames(),
            reference.len() / 2
        );
        let worst = buf.samples().iter().zip(&reference).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-4, "streamed resampling differs by {worst}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn seeking_continues_at_the_frame() {
        let dir = test_dir("seek");
        let path = dir.join("tone.wav");
        write_test_wav(&path, 48_000, 2, &tone(40_000));
        let whole = decode_file(&path, 48_000).unwrap();
        let mut decoder = stream::StreamDecoder::open(&path, Some(48_000)).unwrap();
        decoder.seek(12_345).unwrap();
        let mut piece = Vec::new();
        assert_eq!(decoder.read(&mut piece, 1000).unwrap(), 1000);
        assert_eq!(piece[..], whole.samples()[12_345 * 2..13_345 * 2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resampled_seeking_continues_in_phase() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("seek-resampled");
        let path = dir.join("tone.wav");
        write_test_wav(&path, 44_100, 1, &tone(CHUNK_FRAMES * 3));
        let whole = decode_file(&path, 48_000).unwrap();
        // Chunk starts as the stream reader seeks to them, plus odd frames.
        for frame in [CHUNK_FRAMES, CHUNK_FRAMES * 2, 100, 12_345] {
            let mut decoder = stream::StreamDecoder::open(&path, Some(48_000)).unwrap();
            decoder.seek(frame).unwrap();
            let mut piece = Vec::new();
            assert_eq!(decoder.read(&mut piece, 2000).unwrap(), 2000);
            let reference = &whole.samples()[frame * 2..(frame + 2000) * 2];
            let worst = piece.iter().zip(reference).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-4, "seek to {frame} differs by {worst}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn seeking_to_chunk_starts_is_exact() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("seek-chunks");
        let path = dir.join("tone.wav");
        write_test_wav(&path, 48_000, 1, &tone(CHUNK_FRAMES * 8));
        let whole = decode_file(&path, 48_000).unwrap();
        // Frame / rate in seconds used to round some of these one frame early.
        for chunk in 1..8 {
            let frame = chunk * CHUNK_FRAMES;
            let mut decoder = stream::StreamDecoder::open(&path, Some(48_000)).unwrap();
            decoder.seek(frame).unwrap();
            let mut piece = Vec::new();
            assert_eq!(decoder.read(&mut piece, 100).unwrap(), 100);
            assert_eq!(piece[..], whole.samples()[frame * 2..(frame + 100) * 2], "chunk {chunk}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stream_reader_loads_what_playback_needs() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("reader");
        let path = dir.join("long.wav");
        let frames = CHUNK_FRAMES * 3 + 500;
        write_test_wav(&path, 8_000, 1, &tone(frames));
        let whole = decode_file(&path, 8_000).unwrap();
        let buf = stream::open_stream(&path, 8_000).unwrap();
        let data = buf.stream().unwrap().clone();
        assert_eq!(buf.frames(), frames);

        // Idle: the start is loaded for GO.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !buf.is_ready_at(0) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(buf.is_ready_at(0));
        // A voice far into the file: its chunk and the next follow.
        let slot = data.claim_slot(1).unwrap();
        data.report_position(slot, CHUNK_FRAMES * 2 + 10);
        while !buf.is_ready_at(CHUNK_FRAMES * 3) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for f in [5, CHUNK_FRAMES * 2 + 77, frames - 1] {
            assert_eq!(buf.frame(f), whole.frame(f), "frame {f}");
        }
        assert_eq!(data.underruns(), 0);
        drop(buf);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stream_is_as_long_as_its_decoded_file() {
        let dir = test_dir("frames");
        let path = dir.join("tone.wav");
        // Lengths whose seconds times the rate end a hair above a whole number.
        let rounded_up = |frames: &usize| (*frames as f64 / 48_000.0 * 48_000.0) > *frames as f64;
        let lengths: Vec<usize> = (48_000..49_000).filter(rounded_up).step_by(10).take(5).collect();
        assert_eq!(lengths.len(), 5);
        for frames in lengths {
            write_test_wav(&path, 48_000, 1, &tone(frames));
            assert_eq!(stream::open_stream(&path, 48_000).unwrap().frames(), frames);
            assert_eq!(decode_file(&path, 48_000).unwrap().frames(), frames);
            let resampled = decode_file(&path, 44_100).unwrap().frames();
            assert_eq!(resampled, (frames * 147).div_ceil(160));
            assert_eq!(stream::open_stream(&path, 44_100).unwrap().frames(), resampled);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stream_without_any_audio_is_ready_and_empty() {
        let dir = test_dir("no-data");
        let path = dir.join("header.wav");
        write_test_wav(&path, 8_000, 1, &tone(8_000 * 60));
        // Cut off right after the header, which still says 60 s.
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(44).unwrap();
        let buf = load(&path, 8_000).unwrap();
        assert!(buf.stream().is_some());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !buf.is_ready_at(0) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(buf.is_ready_at(0), "the reader reads the empty start over and over");
        assert_eq!(buf.frames(), 0);
        drop(buf);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_float_samples_are_silence() {
        use crate::loudness::Loudness;
        let dir = test_dir("nan");
        let path = dir.join("float.wav");
        let sine = |i: usize| 0.5 * (i as f32 * 0.1).sin();
        let write = |damaged: &[(usize, f32)]| {
            let mut samples: Vec<f32> = (0..48_000).map(sine).collect();
            for &(i, sample) in damaged {
                samples[i] = sample;
            }
            write_test_wav(&path, 48_000, 2, &vec![0; samples.len() * 2]);
            // Its 16-bit stereo frames become 32-bit float mono ones.
            let mut bytes = std::fs::read(&path).unwrap()[..44].to_vec();
            bytes[20] = 3;
            bytes[22] = 1;
            bytes[34] = 32;
            bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            std::fs::write(&path, bytes).unwrap();
        };
        write(&[]);
        let intact = Loudness::measure(&path, &|| true).unwrap();
        write(&[(10_000, f32::NAN), (20_000, f32::INFINITY), (30_000, f32::NEG_INFINITY)]);
        let damaged = Loudness::measure(&path, &|| true).unwrap();
        assert!((damaged.lufs.unwrap() - intact.lufs.unwrap()).abs() < 0.1, "{damaged:?}, not {intact:?}");
        assert!(damaged.peak_db.unwrap() < 0.0, "{damaged:?}");
        let peaks = peaks::Peaks::build(&path, &|| true).unwrap().overview(10).peaks;
        assert!(peaks.iter().all(|&peak| (0.49..0.51).contains(&peak)), "{peaks:?}");
        let samples = decode_file(&path, 44_100).unwrap();
        assert!(samples.samples().iter().all(|s| s.is_finite()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn implausible_headers_are_refused() {
        let dir = test_dir("implausible");
        let path = dir.join("rate.wav");
        for rate in [1, 50, 500_000_000] {
            write_test_wav(&path, rate, 1, &tone(1000));
            assert_eq!(probe_duration(&path).unwrap_err().reason(), Detail::MediaCorrupt, "{rate} Hz");
            assert_eq!(load(&path, 48_000).unwrap_err().reason(), Detail::MediaCorrupt, "{rate} Hz");
        }
        // A packet of 4 billion frames, in the description at the start of a CAF file.
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formats/pcm24.caf");
        let mut caf = std::fs::read(fixture).unwrap();
        caf[40..44].fill(0xff);
        let path = dir.join("packet.caf");
        std::fs::write(&path, caf).unwrap();
        assert_eq!(load(&path, 48_000).unwrap_err().reason(), Detail::MediaCorrupt);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stream_keeps_every_start_point_ready() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("hints");
        let path = dir.join("long.wav");
        let frames = CHUNK_FRAMES * 14;
        write_test_wav(&path, 8_000, 1, &tone(frames));
        let buf = stream::open_stream(&path, 8_000).unwrap();
        let data = buf.stream().unwrap().clone();
        let wait = |ready: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !ready() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            ready()
        };

        // Two cues on the same file, one from the start, one far into it.
        let late = CHUNK_FRAMES * 12 + 100;
        data.set_hints(vec![0, late]);
        assert!(wait(&|| buf.is_ready_at(0) && buf.is_ready_at(late)));
        // Nothing else is loaded while idle.
        assert!(!data.is_loaded(5));

        // The first cue is gone: its start is released again.
        data.set_hints(vec![late]);
        assert!(wait(&|| !data.is_loaded(0)));
        assert!(buf.is_ready_at(late));
        drop(buf);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn idle_stream_lets_go_of_its_file() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("release");
        let path = dir.join("long.wav");
        let frames = CHUNK_FRAMES * 6;
        write_test_wav(&path, 8_000, 1, &tone(frames));
        let whole = decode_file(&path, 8_000).unwrap();
        let buf = stream::open_stream(&path, 8_000).unwrap();
        let data = buf.stream().unwrap().clone();
        let wait = |ready: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !ready() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            ready()
        };
        assert!(wait(&|| buf.is_ready_at(0)));

        // Idle, the file is closed: Windows lets a copy replace it.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let exclusive = || std::fs::OpenOptions::new().write(true).share_mode(0).open(&path).is_ok();
            assert!(wait(&exclusive), "the idle stream keeps its file open");
        }
        #[cfg(not(windows))]
        std::thread::sleep(std::time::Duration::from_millis(200));

        // Played again, the file is opened again.
        data.set_hints(vec![CHUNK_FRAMES * 3]);
        assert!(wait(&|| data.is_loaded(3)));
        assert_eq!(buf.frame(CHUNK_FRAMES * 3 + 7), whole.frame(CHUNK_FRAMES * 3 + 7));
        assert!(wait(&|| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().write(true).share_mode(0).open(&path).is_ok()
            }
            #[cfg(not(windows))]
            true
        }));

        // Replaced meanwhile: no chunk of the new file joins the old ones.
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_test_wav(&path, 8_000, 1, &tone(frames * 2));
        data.set_hints(vec![CHUNK_FRAMES * 5]);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!data.is_loaded(5));
        drop(buf);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stream_keeps_the_old_position_while_a_jump_fades() {
        use jq_engine::stream::CHUNK_FRAMES;
        let dir = test_dir("evict-delay");
        let path = dir.join("long.wav");
        write_test_wav(&path, 8_000, 1, &tone(CHUNK_FRAMES * 30));
        let buf = stream::open_stream(&path, 8_000).unwrap();
        let data = buf.stream().unwrap().clone();
        let wait = |ready: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !ready() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            ready()
        };
        let slot = data.claim_slot(1).unwrap();
        data.report_position(slot, CHUNK_FRAMES * 5);
        assert!(wait(&|| data.is_loaded(5)));
        // Far jump: the new place loads, the old chunk is still readable.
        data.report_position(slot, CHUNK_FRAMES * 25);
        assert!(wait(&|| data.is_loaded(25)));
        assert!(data.is_loaded(5), "evicted while the crossfade tail may still read it");
        drop(buf);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decodes_wav() {
        let dir = std::env::temp_dir().join(format!("jq-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        write_test_wav(&path, 48_000, 1, &[0, 16_384, -16_384, 32_767]);

        let buf = decode_file(&path, 48_000).unwrap();
        let d = probe_duration(&path).unwrap().unwrap();
        assert!((d - 4.0 / 48_000.0).abs() < 1e-6, "{d}");
        assert_eq!(buf.frames(), 4);
        assert_eq!(buf.frame(1), (0.5, 0.5));
        assert_eq!(buf.frame(2), (-0.5, -0.5));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn write_test_wav(path: &Path, rate: u32, channels: u16, samples: &[i16]) {
        let data_len = (samples.len() * 2) as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        samples.iter().for_each(|s| b.extend_from_slice(&s.to_le_bytes()));
        std::fs::write(path, b).unwrap();
    }
}
