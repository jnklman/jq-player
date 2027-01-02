//! A streamed file played through an arrangement of many short parts
//! scattered over it, in real time: the reader must load along the route
//! fast enough that nothing plays as silence.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{AudioBuffer, Piece};
use jq_media::stream::open_stream;

/// The device rate: the file (44.1 kHz) is resampled, as it often is.
const RATE: u32 = 48_000;

/// A long compressed file: the half second of `vbr.mp3` (an MP3 without a
/// Xing header, whose length jq-media counts) over and over.
fn long_mp3(name: &str, copies: usize) -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formats/vbr.mp3");
    let one = std::fs::read(fixture).unwrap();
    let path = jq_testdir::folder(&format!("jq-media-parts-{name}")).join("long.mp3");
    std::fs::write(&path, one.repeat(copies)).unwrap();
    path
}

/// `count` parts of 0.2 to 0.8 s from anywhere in `frames`, joined by
/// 5 ms crossfades before the split (the default); every fifth one plays
/// twice, every third backwards, every seventh is followed by silence. Always the same.
fn scattered(frames: usize, count: usize) -> Vec<Piece> {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let crossfade = RATE / 200;
    let mut pieces = Vec::new();
    for i in 0..count {
        let len = RATE as usize / 5 + next(RATE as usize * 3 / 5);
        let from = next(frames - len);
        let piece = if i % 3 == 2 { Piece::backwards(from + len - 1, len) } else { Piece::file(from, len) };
        let piece = piece.with_fade(crossfade, 0);
        pieces.push(piece);
        if i % 5 == 4 {
            pieces.push(piece);
        }
        if i % 7 == 6 {
            pieces.push(Piece::silence(RATE as usize / 4).with_fade(crossfade, 0));
        }
    }
    pieces
}

struct Played {
    /// Frames played as silence because their chunk was not loaded.
    underruns: u64,
    /// How long GO waited for the start.
    start: Duration,
    cue_secs: f64,
}

/// Plays `buffer` as a voice does, `speed` times as fast as real time: it
/// waits for its start (as GO does), then never again, reporting its cue
/// position every few milliseconds.
fn play(buffer: &AudioBuffer, speed: f64) -> Played {
    let data = buffer.stream().unwrap();
    let slot = data.claim_slot(1).unwrap();
    data.set_route(slot, Some(buffer.arrangement().unwrap().route().clone()));
    data.report_position(slot, 0);
    let go = Instant::now();
    while !buffer.is_ready_at(0) {
        assert!(go.elapsed() < Duration::from_secs(5), "the start never loaded");
        std::thread::sleep(Duration::from_millis(1));
    }
    let start = go.elapsed();
    let before = data.underruns();
    let began = Instant::now();
    let (mut at, mut sum) = (0, 0.0f32);
    while at < buffer.frames() {
        std::thread::sleep(Duration::from_millis(5));
        let to = ((began.elapsed().as_secs_f64() * RATE as f64 * speed) as usize).min(buffer.frames());
        for n in at..to {
            let (l, r) = buffer.frame(n);
            sum += l.abs() + r.abs();
        }
        at = to;
        data.report_position(slot, at);
    }
    assert!(sum > 0.0);
    data.release_slot(1);
    Played { underruns: data.underruns() - before, start, cue_secs: buffer.frames() as f64 / RATE as f64 }
}

fn run(name: &str, copies: usize, parts: usize, speed: f64) {
    let path = long_mp3(name, copies);
    let source = Arc::new(open_stream(&path, RATE).unwrap());
    let file_secs = source.frames() as f64 / RATE as f64;
    assert!(file_secs > copies as f64 * 0.45, "{file_secs} s");
    let buffer = AudioBuffer::arranged(source.clone(), &scattered(source.frames(), parts));
    let played = play(&buffer, speed);
    println!(
        "{parts} parts over {file_secs:.0} s of MP3, {:.1} s cue at {speed}x: {} underrun frames, start after {:?}",
        played.cue_secs, played.underruns, played.start
    );
    drop((buffer, source));
    std::fs::remove_file(path).ok();
    assert_eq!(played.underruns, 0, "frames played as silence");
}

/// A whole long file backwards: each chunk is a seek of its own.
#[test]
fn a_long_mp3_plays_backwards_without_underruns() {
    let path = long_mp3("backwards", 240);
    let source = Arc::new(open_stream(&path, RATE).unwrap());
    let frames = source.frames();
    let played = play(&AudioBuffer::arranged(source, &[Piece::backwards(frames - 1, frames)]), 8.0);
    std::fs::remove_file(path).ok();
    assert_eq!(played.underruns, 0, "frames played as silence");
}

#[test]
fn scattered_parts_of_a_long_mp3_play_without_underruns() {
    run("short", 240, 40, 3.0);
}

/// About 130 s in real time.
#[test]
#[ignore = "runs in real time for about 130 s"]
fn scattered_parts_of_a_long_mp3_play_without_underruns_in_real_time() {
    run("long", 1200, 200, 1.0);
}
