//! The length of MPEG audio (MP3, MP2) without a Xing, Info or VBRI header,
//! and of AAC as a bare stream (ADTS, `.aac`), which never states it.
//! symphonia estimates it from the first frames, plays no further than that
//! and refuses to seek beyond: a file of variable bitrate that starts with
//! large frames is cut short. Such a file is measured here instead and read
//! by a reader that knows no length, with the measured one in its track.
//!
//! Frames are counted from their headers, without decoding, which reads the
//! whole file. A long file of constant bitrate is told by looking into it
//! about every megabyte (see [`constant_frames`]). What was counted is
//! remembered, as a file is opened again for playing, its waveform and more.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use symphonia::core::errors::{Error, Result};
use symphonia::core::formats::prelude::*;
use symphonia::core::formats::well_known::{FORMAT_ID_ADTS, FORMAT_ID_MP1, FORMAT_ID_MP2, FORMAT_ID_MP3};
use symphonia::core::io::{MediaSource, MediaSourceStream, ReadBytes};
use symphonia::core::meta::Metadata;
use symphonia::core::units::Duration;

use crate::stream::{Stamp, stamp};

/// A file with less audio than this (bytes) is always counted frame by frame.
const COUNT_BELOW: u64 = 4 << 20;
/// Distance between the spots looked at in a longer one.
const SPOT_EVERY: u64 = 1 << 20;
/// MPEG frames in a row that must fit at each spot.
const SPOT_FRAMES: u64 = 8;
/// MPEG frames looked at before the end, where the last one is found.
const END_FRAMES: u64 = 16;
/// Bytes a frame may lie off its place: encoders round them differently.
const TOLERANCE: u64 = 2;
/// Sync word, version, layer, bitrate and sample rate of a frame header.
const SAME: u32 = 0xfffe_fc00;

/// `format` (of the file `path`, just opened) with its real length, if it is
/// MPEG audio or AAC that does not state it. `open` opens the same bytes again, and
/// `probe` finds the reader for them.
pub(crate) fn with_length(
    path: &Path,
    format: Box<dyn FormatReader>,
    open: impl Fn() -> io::Result<Box<dyn MediaSource>>,
    probe: impl Fn(Box<dyn MediaSource>) -> Result<Box<dyn FormatReader>>,
) -> Result<Box<dyn FormatReader>> {
    if ![FORMAT_ID_MP1, FORMAT_ID_MP2, FORMAT_ID_MP3, FORMAT_ID_ADTS].contains(&format.format_info().format) {
        return Ok(format);
    }
    // Encoder delay is only told by the header that also tells the length.
    if format.tracks().iter().any(|track| track.delay.is_some() && track.num_frames.is_some()) {
        return Ok(format);
    }
    // Without the size of the file symphonia cannot estimate: a length it
    // knows now comes from a header.
    let reopen = || probe(Box::new(Unsized(open().map_err(Error::IoError)?)));
    let reader = reopen()?;
    if reader.tracks().iter().all(|track| track.num_frames.is_some()) {
        return Ok(reader);
    }
    // Where the first MPEG frame begins.
    let start = format.into_inner().pos();
    let stamp = stamp(path);
    if let Some(frames) = stamp.and_then(|stamp| remembered(path, stamp)) {
        return Ok(Box::new(Measured::new(reader, frames)));
    }
    let (reader, frames) = match constant_frames(&mut open().map_err(Error::IoError)?, start)? {
        Some(frames) => (reader, frames),
        // Counting leaves the reader at the end.
        None => (reopen()?, count_frames(reader)?),
    };
    if let Some(stamp) = stamp {
        counted().insert(path.to_owned(), (stamp, frames));
    }
    Ok(Box::new(Measured::new(reader, frames)))
}

type Counted = HashMap<PathBuf, (Stamp, u64)>;

/// Audio frames of the files measured so far, as long as they are unchanged.
fn counted() -> MutexGuard<'static, Counted> {
    static COUNTED: LazyLock<Mutex<Counted>> = LazyLock::new(Mutex::default);
    COUNTED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn remembered(path: &Path, stamp: Stamp) -> Option<u64> {
    counted().get(path).filter(|(of, _)| *of == stamp).map(|(_, frames)| *frames)
}

/// Audio frames in the packets of `reader`, as playing it gives them; up to
/// a place it cannot read past.
fn count_frames(mut reader: Box<dyn FormatReader>) -> Result<u64> {
    let mut frames = 0u64;
    loop {
        match reader.next_packet() {
            Ok(Some(packet)) => frames = frames.saturating_add(packet.dur.get()),
            Err(Error::IoError(e)) if e.kind() != io::ErrorKind::UnexpectedEof => {
                return Err(Error::IoError(e));
            }
            Ok(None) | Err(_) => return Ok(frames),
        }
    }
}

/// Audio frames from byte `start` of a file of constant bitrate. `None` if
/// it is short enough to be counted, or may not be one.
///
/// At a constant bitrate every MPEG frame has its place: its number times
/// the bitrate, give or take the padding byte. So frames of the same kind
/// must lie just there at every spot looked at. A variable bitrate changes
/// within a few frames, and a piece of another bitrate between two spots
/// moves what follows off its place, as does a tag in between (only an even
/// number of frames of exactly half or twice the size would not).
fn constant_frames(source: &mut (impl Read + Seek), start: u64) -> Result<Option<u64>> {
    let len = source.seek(SeekFrom::End(0))?.saturating_sub(start);
    if len < COUNT_BELOW {
        return Ok(None);
    }
    let mut first = [0; 4];
    source.seek(SeekFrom::Start(start))?;
    source.read_exact(&mut first)?;
    let first = u32::from_be_bytes(first);
    let Some(kind) = Kind::of(first) else { return Ok(None) };
    let same = |at: &[u8]| {
        let word = u32::from_be_bytes(*at.first_chunk()?);
        ((word ^ first) & SAME == 0).then(|| kind.size() + u64::from(word & 0x200 != 0))
    };
    // Reads from MPEG frame `number` to the end of `buf` and finds it there.
    let mut find = |number: u64, buf: &mut Vec<u8>, bytes: u64| -> Result<Option<usize>> {
        let from = kind.place(number).saturating_sub(TOLERANCE);
        source.seek(SeekFrom::Start(start + from))?;
        buf.clear();
        source.by_ref().take(bytes).read_to_end(buf)?;
        Ok((0..=2 * TOLERANCE as usize).find(|&at| buf.get(at..).is_some_and(|at| same(at).is_some())))
    };
    let mut buf = Vec::new();
    let spot_bytes = (SPOT_FRAMES + 1) * (kind.size() + 1);
    for spot in 1..len / SPOT_EVERY {
        let Some(mut at) = find(kind.number(spot * SPOT_EVERY), &mut buf, spot_bytes)? else {
            return Ok(None);
        };
        for _ in 0..SPOT_FRAMES {
            let Some(size) = buf.get(at..).and_then(same) else { return Ok(None) };
            at += size as usize;
        }
    }
    // To the last whole frame, and no other one in what is left.
    let mut number = kind.number(len).saturating_sub(END_FRAMES);
    let Some(mut at) = find(number, &mut buf, u64::MAX)? else { return Ok(None) };
    while let Some(size) = buf.get(at..).and_then(same) {
        if buf.len() < at + size as usize {
            // Cut off in the middle, so not played.
            return Ok(Some(number * kind.samples));
        }
        at += size as usize;
        number += 1;
    }
    let sync =
        buf.get(at..).unwrap_or_default().windows(2).any(|two| two[0] == 0xff && two[1] & 0xe0 == 0xe0);
    Ok((!sync).then(|| number * kind.samples))
}

/// What the header of an MPEG frame says about its size and length.
struct Kind {
    /// Audio frames per MPEG frame.
    samples: u64,
    bitrate: u64,
    rate: u64,
}

impl Kind {
    /// `None` for anything but a layer 2 or 3 header with a bitrate.
    fn of(header: u32) -> Option<Self> {
        // MPEG-1 layer 3 and layer 2, then MPEG-2 and 2.5 for both.
        const KBPS: [[u64; 14]; 3] = [
            [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
            [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
            [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let bits = |shift: u32, mask: u32| (header >> shift & mask) as usize;
        if header >> 21 != 0x7ff {
            return None;
        }
        let divisor = match bits(19, 3) {
            0b11 => 1,
            0b10 => 2,
            0b00 => 4,
            _ => return None,
        };
        let layer2 = match bits(17, 3) {
            0b01 => false,
            0b10 => true,
            _ => return None,
        };
        let table = if divisor > 1 { 2 } else { usize::from(layer2) };
        Some(Self {
            samples: if divisor > 1 && !layer2 { 576 } else { 1152 },
            bitrate: KBPS[table].get(bits(12, 15).checked_sub(1)?)? * 1000,
            rate: [44_100, 48_000, 32_000].get(bits(10, 3))? / divisor,
        })
    }

    /// Bytes of an MPEG frame without its padding byte.
    fn size(&self) -> u64 {
        self.place(1)
    }

    /// Bytes before MPEG frame `number`.
    fn place(&self, number: u64) -> u64 {
        number * self.samples / 8 * self.bitrate / self.rate
    }

    /// The MPEG frame at byte `place`.
    fn number(&self, place: u64) -> u64 {
        place * self.rate / (self.samples / 8 * self.bitrate)
    }
}

/// A source that does not tell its size.
struct Unsized(Box<dyn MediaSource>);

impl Read for Unsized {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for Unsized {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl MediaSource for Unsized {
    fn is_seekable(&self) -> bool {
        self.0.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// symphonia's reader with the measured length in its track.
struct Measured {
    reader: Box<dyn FormatReader>,
    tracks: Vec<Track>,
    media_info: MediaInfo,
}

impl Measured {
    fn new(reader: Box<dyn FormatReader>, frames: u64) -> Self {
        let mut tracks = reader.tracks().to_vec();
        for track in &mut tracks {
            track.with_num_frames(frames).with_duration(Duration::from(frames));
        }
        let media_info = tracks.first().map_or_else(|| *reader.media_info(), MediaInfo::from_track);
        Self { reader, tracks, media_info }
    }
}

impl FormatReader for Measured {
    fn format_info(&self) -> &FormatInfo {
        self.reader.format_info()
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.reader.metadata()
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        self.reader.next_packet()
    }

    fn seek(&mut self, mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        self.reader.seek(mode, to)
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.reader.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::stream::{StreamDecoder, open_stream};
    use crate::tests::test_dir;
    use crate::{decode_file, probe_duration};

    const KBPS_32: u8 = 1;
    const KBPS_128: u8 = 9;
    const KBPS_320: u8 = 14;

    /// Silent MP3 frames at 44.1 kHz, padded the way encoders do.
    fn frames(bitrate: u8, count: u64) -> Vec<u8> {
        let kind = Kind::of(u32::from_be_bytes([0xff, 0xfb, bitrate << 4, 0])).unwrap();
        let mut bytes = Vec::new();
        for number in 0..count {
            let size = kind.place(number + 1) - kind.place(number);
            let padding = u8::from(size > kind.size()) << 1;
            bytes.extend_from_slice(&[0xff, 0xfb, bitrate << 4 | padding, 0]);
            bytes.resize(bytes.len() + size as usize - 4, 0);
        }
        bytes
    }

    fn constant(bytes: Vec<u8>) -> Option<u64> {
        constant_frames(&mut Cursor::new(bytes), 0).unwrap().map(|frames| frames / 1152)
    }

    fn test_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = test_dir(&format!("mpeg-{name}")).join("test.mp3");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Audio frames of the length stated when a file is added.
    fn probed(path: &Path) -> u64 {
        (probe_duration(path).unwrap().unwrap() * 44_100.0).round() as u64
    }

    #[test]
    fn a_file_of_variable_bitrate_without_a_header_keeps_its_length() {
        let path = test_file("variable", &[frames(KBPS_320, 100), frames(KBPS_32, 3000)].concat());
        let frames = 3100 * 1152;
        assert_eq!(probed(&path), frames as u64);
        assert_eq!(decode_file(&path, 44_100).unwrap().frames(), frames);
        assert_eq!(open_stream(&path, 44_100).unwrap().frames(), frames);
        let mut decoder = StreamDecoder::open(&path, None).unwrap();
        decoder.seek(frames - 1000).unwrap();
        assert_eq!(decoder.read(&mut Vec::new(), 5000).unwrap(), 1000);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_bare_aac_stream_keeps_its_length() {
        // Sound, then silence, whose frames are far smaller.
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formats/adts.aac");
        let frames = decode_file(&sound, 44_100).unwrap().frames() + 2000 * 1024;
        let silence = [0xff, 0xf1, 0x50, 0x80, 0x01, 0xbf, 0xfc, 0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];
        let path = test_file("adts", &[std::fs::read(sound).unwrap(), silence.repeat(2000)].concat());
        assert_eq!(probed(&path), frames as u64);
        assert_eq!(decode_file(&path, 44_100).unwrap().frames(), frames);
        assert_eq!(open_stream(&path, 44_100).unwrap().frames(), frames);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_changed_file_is_counted_anew() {
        let path = test_file("changed", &frames(KBPS_128, 100));
        assert_eq!(decode_file(&path, 44_100).unwrap().frames(), 100 * 1152);
        std::fs::write(&path, frames(KBPS_128, 200)).unwrap();
        assert_eq!(decode_file(&path, 44_100).unwrap().frames(), 200 * 1152);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_long_file_of_constant_bitrate_is_not_counted() {
        let count = 13_000;
        let whole = frames(KBPS_128, count);
        assert!(whole.len() as u64 > COUNT_BELOW);
        assert_eq!(constant(whole.clone()), Some(count));
        let mut tag = b"TAG".to_vec();
        tag.resize(128, b' ');
        assert_eq!(constant([whole.clone(), tag].concat()), Some(count), "with an ID3v1 tag");
        assert_eq!(constant(whole[..whole.len() - 10].to_vec()), Some(count - 1), "last frame cut off");

        let path = test_file("constant", &whole);
        assert_eq!(probed(&path), count * 1152);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_file_that_may_not_be_of_constant_bitrate_is_counted() {
        let (some, many) = (frames(KBPS_128, 5000), frames(KBPS_128, 9000));
        assert_eq!(constant(many.clone()), None, "short");
        let piece = |bytes: &[u8]| constant([&some, bytes, &many].concat());
        assert_eq!(piece(&[]), Some(14_000));
        assert_eq!(piece(&frames(KBPS_320, 31)), None, "a piece between two spots");
        assert_eq!(piece(&frames(KBPS_32, 3001)), None);
        assert_eq!(piece(b"TAG, as files joined to one have it"), None);
        assert_eq!(constant([some, many, frames(KBPS_32, 6)].concat()), None, "at the end");
    }
}
