//! A sound cue's parts at playback: its file arranged into the cue's own
//! time line ([`cue_buffer`]), so that everything the runner does with the
//! voice (start, end, vamps, marks, fades, seeks, positions) counts in cue
//! frames; and where in the file a start in cue time reads first
//! ([`file_places`]), for the stream hints and the preload plan, which count
//! in file frames. Without parts the file plays as it is.

use std::sync::Arc;

use jq_engine::stream::CHUNK_FRAMES;
use jq_engine::{AudioBuffer, Piece, db_to_gain};
use jq_media::START_FRAMES;
use jq_show::SoundCue;
use jq_show::parts::{Join, Pass, join};

use crate::runner::frames_of;

/// The pieces the parts of `s` make of a file of `file_secs` seconds, at
/// `rate` frames a second (without parts, but reversed: the whole file as one); empty where the file plays as it is.
///
/// Cue edges are rounded to frames (each piece ends at its rounded cue
/// end), so cue time never drifts from the frames however many pieces there
/// are; a piece that goes on in the file where the one before it ended
/// starts at that one's last frame + 1, so the engine sees the join as
/// continuous (and a split alone changes nothing). Levels are relative to
/// the loudest part ([`SoundCue::loudest_part_db`]), which the cue's
/// level makes up.
pub fn pieces(s: &SoundCue, file_secs: f64, rate: f64) -> Vec<Piece> {
    let frames = |secs: f64| frames_of(secs, rate);
    let loudest = s.loudest_part_db();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut at = 0usize;
    let mut prev: Option<Pass> = None;
    for pass in s.resolve(file_secs) {
        let len = frames(pass.at + pass.len).saturating_sub(at);
        let from = pass.from.map(|from| {
            let goes_on = prev.is_some_and(|prev| join(&prev, &pass) != Join::Jump);
            let after = |piece: &Piece| piece.file_frame(isize::try_from(piece.len).ok()?);
            match pieces.last().filter(|_| goes_on).and_then(after) {
                Some(after) => after,
                // Its last frame is the one before its range's end.
                None if pass.reversed => frames(from + pass.len).saturating_sub(1),
                None => frames(from),
            }
        });
        let fade = |secs: f64| frames(secs).min(u32::MAX as usize) as u32;
        pieces.push(Piece {
            from,
            reversed: pass.reversed,
            len,
            gain: db_to_gain((pass.gain_db - loudest) as f32),
            before: fade(pass.before),
            after: fade(pass.after),
            power: pass.power,
        });
        prev = Some(pass);
        at += len;
    }
    pieces
}

/// What sound cue `s` plays: `file` itself, or with parts `file`
/// arranged by them (control thread; allocates).
pub fn cue_buffer(s: &SoundCue, file: Arc<AudioBuffer>) -> Arc<AudioBuffer> {
    let rate = f64::from(file.sample_rate());
    let pieces = pieces(s, file.frames() as f64 / rate, rate);
    if pieces.is_empty() && !s.has_parts() {
        return file;
    }
    Arc::new(AudioBuffer::arranged(file, &pieces))
}

/// `file` played as `like` plays its file: arranged by the same pieces if
/// `like` is an arrangement (a fast-forward's stand-in for the file, see
/// `crate::forward`), else as it is.
pub fn rearranged(like: &AudioBuffer, file: Arc<AudioBuffer>) -> Arc<AudioBuffer> {
    match like.arrangement() {
        Some(a) => {
            let pieces: Vec<Piece> = a.pieces().map(|(_, piece)| piece).collect();
            Arc::new(AudioBuffer::arranged(file, &pieces))
        }
        None => file,
    }
}

/// The frames of its file (of `file_frames` frames, if known, at `rate`)
/// that sound cue `s` starts reading at when it starts at cue frame
/// `start`: `start` itself without parts; with them, the place of every
/// piece that the first [`START_FRAMES`] cue frames read (a short first
/// part needs the next one's start too), including where a fade into a
/// piece reads before it. A place stands for what follows it, so a piece
/// read backwards has a second one, a chunk further down. Never empty, so the file is still asked for when
/// nothing of it plays there.
pub fn file_places(s: &SoundCue, start: usize, file_frames: Option<usize>, rate: f64) -> Vec<usize> {
    if !s.has_parts() && !s.reversed {
        return vec![start];
    }
    let file_secs = file_frames.map_or(f64::INFINITY, |frames| frames as f64 / rate);
    let pieces = pieces(s, file_secs, rate);
    let end = start.saturating_add(START_FRAMES);
    let mut places = Vec::new();
    let mut at = 0usize;
    for (i, piece) in pieces.iter().enumerate() {
        if at >= end.saturating_add(piece.before as usize) {
            break;
        }
        let before = if i == 0 { 0 } else { piece.before as usize };
        let after = pieces.get(i + 1).map_or(0, |next| next.after as usize);
        let (reads_from, reads_to) = (at.saturating_sub(before), at + piece.len + after);
        if let Some(from) = piece.from
            && reads_from < end
            && reads_to > start
        {
            let cue = start.max(reads_from);
            let mut add = |place: usize| {
                if !places.contains(&place) {
                    places.push(place);
                }
            };
            if piece.reversed {
                let last = file_frames.map_or(usize::MAX, |frames| frames.saturating_sub(1));
                let place = (from + at).saturating_sub(cue).min(last);
                let bottom = (from + 1).saturating_sub(piece.len + after);
                add(place);
                add(place.saturating_sub(CHUNK_FRAMES).max(bottom).min(place));
            } else {
                add((from + cue).saturating_sub(at));
            }
        }
        at += piece.len;
    }
    if places.is_empty() {
        places.push(0);
    }
    places
}

#[cfg(test)]
mod tests {
    use jq_show::Part;

    use super::*;

    fn sound(parts: Vec<Part>) -> SoundCue {
        let mut s: SoundCue = serde_json::from_str(r#"{"file": "a.wav"}"#).unwrap();
        s.parts = parts;
        s
    }

    #[test]
    fn edges_are_rounded_and_continuous_joins_stay_continuous() {
        // 3 frames a second: 0.5 s is 1.5 frames.
        let s = sound(vec![Part::file(0.0, 0.5), Part::file(0.5, 1.0), Part::file(2.0, 2.5)]);
        let pieces = pieces(&s, 10.0, 3.0);
        let (froms, lens): (Vec<_>, Vec<_>) = pieces.iter().map(|p| (p.from, p.len)).unzip();
        assert_eq!(froms, [Some(0), Some(2), Some(6)]);
        assert_eq!(lens, [2, 1, 2], "each ends at its rounded cue end: 2, 3, 5");
        assert_eq!(jq_engine::join(&pieces[0], &pieces[1]), jq_engine::Join::Same);
    }

    #[test]
    fn a_reversed_part_begins_with_the_last_frame_of_its_range() {
        // 3 frames a second, split at 1.5 s, which is no whole frame.
        let whole = sound(vec![Part::file(1.0, 2.0).reversed(true)]);
        assert_eq!(pieces(&whole, 10.0, 3.0), [Piece::backwards(5, 3)]);
        let split = sound(vec![Part::file(1.5, 2.0).reversed(true), Part::file(1.0, 1.5).reversed(true)]);
        let pieces = pieces(&split, 10.0, 3.0);
        assert_eq!(pieces, [Piece::backwards(5, 2), Piece::backwards(3, 1)]);
        assert_eq!(jq_engine::join(&pieces[0], &pieces[1]), jq_engine::Join::Same);
    }

    #[test]
    fn a_reversed_start_reads_the_chunks_below_it() {
        let rate = 48_000.0;
        let s = sound(vec![Part::file(0.0, 100.0).reversed(true)]);
        let last = 4_800_000 - 1;
        assert_eq!(file_places(&s, 0, Some(last + 1), rate), [last, last - CHUNK_FRAMES]);
        assert_eq!(file_places(&s, 1000, Some(last + 1), rate), [last - 1000, last - 1000 - CHUNK_FRAMES]);
        let short = sound(vec![Part::file(10.0, 10.5).reversed(true)]);
        // As a whole, without parts; while its length is not known, nothing better than the file's start.
        let whole = SoundCue { reversed: true, ..sound(vec![]) };
        assert_eq!(file_places(&whole, 0, Some(last + 1), rate), [last, last - CHUNK_FRAMES]);
        assert_eq!(file_places(&whole, 0, None, rate), [0]);
        let file =
            |frames: usize| Arc::new(AudioBuffer::from_interleaved_stereo(48_000, vec![0.0; 2 * frames]));
        let buffer = cue_buffer(&whole, file(100));
        let played: Vec<Piece> = buffer.arrangement().unwrap().pieces().map(|(_, piece)| piece).collect();
        assert_eq!(played, [Piece::backwards(99, 100)]);
        assert!(cue_buffer(&sound(vec![]), file(100)).arrangement().is_none());
        assert_eq!(file_places(&short, 0, None, rate), [503_999, 480_000], "not below the part");
    }

    #[test]
    fn levels_are_below_the_loudest_part() {
        let s = sound(vec![Part::file(0.0, 1.0).gain(-6.0), Part::file(1.0, 2.0).gain(6.0)]);
        assert_eq!(s.loudest_part_db(), 6.0);
        let gains: Vec<f32> = pieces(&s, 10.0, 100.0).iter().map(|p| p.gain).collect();
        assert!((gains[0] - 10f32.powf(-12.0 / 20.0)).abs() < 1e-6 && gains[1] == 1.0, "{gains:?}");
        assert_eq!(sound(vec![]).loudest_part_db(), 0.0);
        assert_eq!(sound(vec![Part::silence(1.0)]).loudest_part_db(), 0.0);
    }

    #[test]
    fn a_start_reads_every_piece_of_its_first_seconds() {
        let rate = 48_000.0;
        let budget = START_FRAMES as f64 / rate;
        // A short first part: the next one's start is needed too.
        let s = sound(vec![Part::file(50.0, 50.5), Part::file(10.0, 10.0 + budget), Part::file(90.0, 99.0)]);
        // The crossfade into the second part (5 ms before the split) reads before it.
        assert_eq!(file_places(&s, 0, None, rate), [2_400_000, 480_000 - 240]);
        // From within the second: it, and the third, which the budget reaches.
        assert_eq!(file_places(&s, 48_000, Some(4_800_000), rate), [504_000, 4_320_000 - 240]);
        // Without parts, the start itself.
        assert_eq!(file_places(&sound(vec![]), 1234, None, rate), [1234]);
        // Nothing to read (past the end, or silence only): the file's start.
        assert_eq!(file_places(&sound(vec![Part::silence(1.0)]), 0, None, rate), [0]);
    }
}
