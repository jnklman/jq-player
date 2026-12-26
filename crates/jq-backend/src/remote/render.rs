//! Previews for remote devices: a sound cue rendered offline by the app's
//! own engine, as the host's preview plays it ([`PreviewSound`]: part,
//! parts, level, balance, speed and pitch, fade-in, end fade and effects), into a
//! 16-bit stereo WAV the device's browser plays with a plain `<audio>` element.
//!
//! The length is known before the first sample (the part of the cue, in
//! cue time, at the cue's rate, and about as long as its effects ring on), so the WAV is served while it is rendered;
//! a request for a part not rendered yet waits for it; the device hears how far it got ([`Report`]). A cue with parts
//! plays its file arranged by them ([`PreviewSound::buffer`]): everything here counts in cue frames, and a streamed
//! file's reader follows the arrangement. Rendering runs on a thread of its own, one preview at a time, as fast as it
//! goes while no cue runs and else at most `PACE` times faster than real time, and reads the file itself: the show's
//! buffers, its streams and its audio thread are never touched. A rendering goes into a file of its own in a folder
//! of the app's cache (about 11 MB a minute), not into memory; there is one per device: a new one replaces it, and it
//! is dropped after [`IDLE`] without a request or an open download. A dropped rendering's file is deleted, the whole folder when the
//! program ends ([`Previews::clear`]) and, after a crash, when it starts again ([`Previews::new`]).

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use jq_core::PreviewSound;
use jq_engine::{AudioBuffer, EngineConfig, Event, LONGEST_TAIL};
use serde::Serialize;
use tokio::sync::watch;

use jq_core::error::{AppError, Error};

/// Sample rate of the WAV.
pub const RATE: u32 = 48_000;
/// Longest preview, seconds of output; a longer cue is cut there.
pub const MAX_SECS: f64 = 20.0 * 60.0;
/// The fade at the end of a tail that is as good as over ([`PreviewSound::tail`]), seconds. A longer one the engine has
/// faded out itself by [`LONGEST_TAIL`].
const TAIL_FADE: f64 = 0.3;
/// While cues run, renders at most this much faster than real time: well
/// ahead of the device's playback, and gentle on the CPU the show needs.
const PACE: f64 = 4.0;
/// The device hears of the progress in steps of this many seconds.
const REPORT_STEP: f64 = 1.0;
/// Output frames per block.
const BLOCK: usize = 1024;
/// What a voice reads ahead of its output at most, seconds of output: keeping
/// the pitch at another rate needs some 0.3 s.
const READ_AHEAD: f64 = 0.5;
/// A streamed file whose next part takes longer than this to load fails.
const LOAD_WAIT: Duration = Duration::from_secs(10);
/// A rendering nobody asked for for this long is dropped, unless a download of it still stands open.
pub const IDLE: Duration = Duration::from_secs(120);
/// Bytes of the WAV header.
const HEADER: usize = 44;
/// Bytes per frame: two 16-bit channels.
const FRAME_BYTES: usize = 4;
/// How long [`Previews::clear`] tries to delete the folder: the rendering
/// thread may still be closing a file.
const CLEAR_WAIT: Duration = Duration::from_millis(500);

/// How far a rendering got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Bytes ready, from the start (the header first).
    Ready(usize),
    /// Failed or replaced: the rest never comes.
    Ended,
}

/// How far a device's preview is rendered, for its player (the
/// `preview_progress` event): it can only move to what is there.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// Of the preview ([`Render::id`]).
    pub id: String,
    /// Seconds rendered from the start.
    pub rendered: f64,
    pub done: bool,
    /// It stopped with an error: the rest never comes.
    pub failed: bool,
}

type Reports = Arc<watch::Sender<Option<Report>>>;

/// One device's preview, being rendered or done.
pub struct Render {
    /// Random, the last part of its URL.
    pub id: String,
    /// The device it is for.
    pub client: String,
    /// Bytes of the whole WAV.
    pub len: usize,
    /// Seconds.
    pub duration: f64,
    /// The WAV as far as it is rendered; deleted with the rendering.
    path: PathBuf,
    progress: watch::Sender<Progress>,
    /// The device's progress reports.
    reports: Reports,
    cancelled: AtomicBool,
    last_used: Mutex<Instant>,
    /// Downloads that stand open ([`Render::reading`]).
    readers: AtomicUsize,
}

/// A download of a rendering, kept as long as it stands open.
pub struct Reading(Arc<Render>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.touch();
        self.0.readers.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Render {
    /// A rendering of `frames` frames, its file in `dir` with the header.
    fn new(client: &str, frames: usize, dir: &Path, reports: Reports) -> Result<Self, String> {
        let id = crate::random::random_hex(16);
        let path = dir.join(format!("{id}.wav"));
        // The device hears of a failure, not where the file is.
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, wav_header(frames)).map_err(|e| e.to_string())?;
        Ok(Self {
            id,
            client: client.to_owned(),
            len: HEADER + frames * FRAME_BYTES,
            duration: frames as f64 / RATE as f64,
            path,
            progress: watch::Sender::new(Progress::Ready(HEADER)),
            reports,
            cancelled: AtomicBool::new(false),
            last_used: Mutex::new(Instant::now()),
            readers: AtomicUsize::new(0),
        })
    }

    pub fn progress(&self) -> watch::Receiver<Progress> {
        self.progress.subscribe()
    }

    /// The bytes of `range`, as far as they are rendered. Reads the disk:
    /// call it off the async runtime.
    pub fn read(&self, range: Range<usize>) -> Result<Vec<u8>, String> {
        let ready = match *self.progress.borrow() {
            Progress::Ready(ready) => ready,
            Progress::Ended => self.len,
        };
        let range = range.start.min(ready)..range.end.min(ready);
        let failed = |e: std::io::Error| format!("{}: {e}", self.path.display());
        let mut file = File::open(&self.path).map_err(failed)?;
        file.seek(SeekFrom::Start(range.start as u64)).map_err(failed)?;
        let mut bytes = vec![0; range.len()];
        file.read_exact(&mut bytes).map_err(failed)?;
        Ok(bytes)
    }

    /// Someone asked for it: it is kept another [`IDLE`].
    pub fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    /// Keeps it as long as the guard lives: a paused player takes nothing, but goes on with the same download.
    pub fn reading(self: &Arc<Self>) -> Reading {
        self.readers.fetch_add(1, Ordering::Relaxed);
        Reading(self.clone())
    }

    /// Stops rendering it; requests waiting for the rest end.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.progress.send_replace(Progress::Ended);
    }

    /// It failed: as [`Render::cancel`], and the device's player hears of it.
    fn fail(&self) {
        self.cancel();
        self.report(|report| report.failed = true);
    }

    /// Changes the device's report, if it is about this preview (not about
    /// the one that replaced it).
    fn report(&self, change: impl FnOnce(&mut Report)) {
        self.reports.send_if_modified(|report| match report {
            Some(report) if report.id == self.id => {
                let was = report.clone();
                change(report);
                *report != was
            }
            _ => false,
        });
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn idle(&self, now: Instant) -> bool {
        self.readers.load(Ordering::Relaxed) == 0 && now.duration_since(*lock(&self.last_used)) > IDLE
    }

    /// `ready` bytes are in the file now.
    fn rendered(&self, ready: usize) {
        self.progress.send_if_modified(|p| {
            let more = *p != Progress::Ended;
            if more {
                *p = Progress::Ready(ready);
            }
            more
        });
        let secs = (ready - HEADER) as f64 / FRAME_BYTES as f64 / RATE as f64;
        let done = ready >= self.len;
        self.report(|report| {
            if done || secs - report.rendered >= REPORT_STEP {
                (report.rendered, report.done) = (if done { self.duration } else { secs }, done);
            }
        });
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        // Nobody reads it any more (each read opens the file for itself).
        let _ = std::fs::remove_file(&self.path);
    }
}

struct Job {
    render: Arc<Render>,
    sound: PreviewSound,
    buffer: Arc<AudioBuffer>,
    /// Frames of the cue (with parts, of its arrangement of the file).
    part: Range<usize>,
    /// At most [`PACE`] times real time (cues run).
    paced: bool,
}

/// The devices' previews and the thread rendering them.
pub struct Previews {
    /// Folder of the renderings' files; only theirs.
    dir: PathBuf,
    /// By device.
    renders: Mutex<HashMap<String, Arc<Render>>>,
    /// Progress of each device's preview, for its pages.
    reports: Mutex<HashMap<String, Reports>>,
    jobs: OnceLock<Sender<Job>>,
}

impl Previews {
    /// Previews with their files in `dir`; what is left there (the program
    /// did not end normally) is deleted.
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        Self {
            dir,
            renders: Mutex::new(HashMap::new()),
            reports: Mutex::new(HashMap::new()),
            jobs: OnceLock::new(),
        }
    }

    /// Drops every preview and deletes the folder (the program ends).
    pub fn clear(&self) {
        let renders: Vec<_> = lock(&self.renders).drain().map(|(_, render)| render).collect();
        for render in &renders {
            render.cancel();
        }
        drop(renders);
        let deadline = Instant::now() + CLEAR_WAIT;
        while self.dir.exists() && std::fs::remove_dir_all(&self.dir).is_err() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The progress of device `client`'s preview, now and later.
    pub fn follow(&self, client: &str) -> watch::Receiver<Option<Report>> {
        self.reports_of(client).subscribe()
    }

    fn reports_of(&self, client: &str) -> Reports {
        lock(&self.reports)
            .entry(client.to_owned())
            .or_insert_with(|| Arc::new(watch::Sender::new(None)))
            .clone()
    }

    /// Opens the file of `sound` and queues its rendering for device
    /// `client`, replacing the device's last preview; `paced` (cues run): at
    /// most `PACE` times real time. Reads the disk: call it off the async
    /// runtime.
    pub fn start(&self, client: &str, sound: PreviewSound, paced: bool) -> Result<Arc<Render>, Error> {
        // With parts, the cue's arrangement of the file (all below in cue frames).
        let buffer = sound.buffer(Arc::new(jq_media::load(&sound.path, RATE).map_err(|e| e.detail())?));
        let part = part(&sound, buffer.frames());
        let reports = self.reports_of(client);
        let render = Arc::new(Render::new(client, length(&sound, &part), &self.dir, reports.clone())?);
        if let Some(old) = lock(&self.renders).insert(client.to_owned(), render.clone()) {
            old.cancel();
        }
        reports.send_replace(Some(Report {
            id: render.id.clone(),
            rendered: 0.0,
            done: render.len == HEADER,
            failed: false,
        }));
        let job = Job { render: render.clone(), sound, buffer, part, paced };
        if self.jobs.get_or_init(spawn_worker).send(job).is_err() {
            render.cancel();
            return Err(AppError::RemoteCrashed.into());
        }
        Ok(render)
    }

    /// The preview whose URL ends in `id`.
    pub fn get(&self, id: &str) -> Option<Arc<Render>> {
        lock(&self.renders).values().find(|r| r.id == id).cloned()
    }

    /// Drops the previews nobody asked for lately, and those of devices
    /// that may no longer preview.
    pub fn sweep(&self, may_preview: impl Fn(&str) -> bool) {
        let now = Instant::now();
        lock(&self.renders).retain(|client, render| {
            let keep = !render.idle(now) && may_preview(client);
            if !keep {
                render.cancel();
            }
            keep
        });
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.clear();
    }
}

fn spawn_worker() -> Sender<Job> {
    let (jobs, queue) = mpsc::channel::<Job>();
    let spawned = std::thread::Builder::new().name("jq-remote-render".into()).spawn(move || {
        for job in queue {
            if job.render.cancelled() {
                continue;
            }
            // A failure ends this preview (the device's player stops), never the thread.
            let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(&job)));
            if !matches!(rendered, Ok(Ok(()))) {
                job.render.fail();
            }
        }
    });
    // Without the thread the queue's receiver is gone: every job then fails
    // at `send`, which `start` reports.
    drop(spawned);
    jobs
}

/// Frames of the cue (of `frames`) the preview plays: its start–end, cut
/// at [`MAX_SECS`] of output.
fn part(sound: &PreviewSound, frames: usize) -> Range<usize> {
    let at = |secs: f64| ((secs.max(0.0) * RATE as f64).round() as usize).min(frames);
    let start = at(sound.start);
    let end = sound.end.map_or(frames, at).max(start);
    let longest = (MAX_SECS * RATE as f64 * sound.rate.max(0.01) as f64) as usize;
    start..end.min(start.saturating_add(longest))
}

/// Output frames of `part` played at `rate` cue frames per output frame.
fn output_frames(part: &Range<usize>, rate: f32) -> usize {
    (part.len() as f64 / rate.max(0.01) as f64).ceil() as usize
}

/// Output frames of the tail after `part` of `sound`: none without one.
fn tail_frames(sound: &PreviewSound, part: &Range<usize>) -> usize {
    let tail = sound.tail();
    if tail <= 0.0 {
        return 0;
    }
    let room = ((MAX_SECS * f64::from(RATE)) as usize).saturating_sub(output_frames(part, sound.rate));
    (((tail + TAIL_FADE).min(LONGEST_TAIL.as_secs_f64()) * f64::from(RATE)) as usize).min(room)
}

/// Output frames of a whole preview.
fn length(sound: &PreviewSound, part: &Range<usize>) -> usize {
    output_frames(part, sound.rate) + tail_frames(sound, part)
}

fn render(job: &Job) -> Result<(), Error> {
    let (render, buffer, part) = (&job.render, &job.buffer, &job.part);
    let frames = (render.len - HEADER) / FRAME_BYTES;
    // What is left of the tail at the end goes smoothly.
    let fade = tail_frames(&job.sound, part).min((TAIL_FADE * f64::from(RATE)) as usize);
    let config = EngineConfig {
        max_voices: 1,
        stretchers: 1,
        // A position per block: a streamed file's reader follows it.
        report_rate_hz: RATE / BLOCK as u32,
        ..EngineConfig::new(RATE, 2)
    };
    let (mut controller, mut mixer) = jq_engine::engine(config);
    let failed = |e: std::io::Error| format!("{}: {e}", render.path.display());
    let mut file = std::fs::OpenOptions::new().append(true).open(&render.path).map_err(failed)?;
    let params = job.sound.voice(buffer.clone(), part.start, part.end, 0, |d| controller.frames(d));
    controller.play(params).map_err(|e| e.detail())?;
    let rate = job.sound.rate.max(0.01) as f64;
    let (began, mut done, mut finished) = (Instant::now(), 0, false);
    let mut block = vec![0f32; BLOCK * 2];
    let mut bytes = Vec::with_capacity(BLOCK * FRAME_BYTES);
    while done < frames {
        if render.cancelled() {
            return Ok(());
        }
        let n = BLOCK.min(frames - done);
        let out = &mut block[..n * 2];
        out.fill(0.0);
        if !finished {
            // The cue frames this block reads, loaded first (a streamed file;
            // an arrangement waits for the places of the file they read).
            let last = part.end.saturating_sub(1);
            let ahead = part.start + (((done + n) as f64 + READ_AHEAD * RATE as f64) * rate).ceil() as usize;
            wait_loaded(render, buffer, (part.start + (done as f64 * rate) as usize).min(last))?;
            wait_loaded(render, buffer, ahead.min(last))?;
            mixer.process(out);
            finished = controller.poll_events().any(|e| matches!(e, Event::Finished { .. }));
        }
        if fade > 0 {
            for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let gain = ((frames - done - i) as f32 / fade as f32).min(1.0);
                frame.iter_mut().for_each(|sample| *sample *= gain);
            }
        }
        bytes.clear();
        for sample in out.iter() {
            let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            bytes.extend_from_slice(&pcm.to_le_bytes());
        }
        file.write_all(&bytes).map_err(failed)?;
        done += n;
        render.rendered(HEADER + done * FRAME_BYTES);
        let due = began + Duration::from_secs_f64(done as f64 / RATE as f64 / PACE);
        if job.paced
            && let Some(wait) = due.checked_duration_since(Instant::now())
        {
            std::thread::sleep(wait);
        }
    }
    Ok(())
}

/// Waits until frame `at` of a streamed buffer is loaded.
fn wait_loaded(render: &Render, buffer: &AudioBuffer, at: usize) -> Result<(), Error> {
    let deadline = Instant::now() + LOAD_WAIT;
    while at < buffer.frames() && !buffer.is_ready_at(at) {
        if render.cancelled() || Instant::now() > deadline {
            return Err(AppError::RemotePreviewSlow.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// The header of a 16-bit stereo WAV of `frames` frames at [`RATE`].
pub(crate) fn wav_header(frames: usize) -> [u8; HEADER] {
    let data = (frames * FRAME_BYTES).min(u32::MAX as usize - HEADER) as u32;
    let mut h = [0u8; HEADER];
    let mut put = |at: usize, bytes: &[u8]| h[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"RIFF");
    put(4, &(data + HEADER as u32 - 8).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes()); // PCM
    put(22, &2u16.to_le_bytes()); // channels
    put(24, &RATE.to_le_bytes());
    put(28, &(RATE * FRAME_BYTES as u32).to_le_bytes());
    put(32, &(FRAME_BYTES as u16).to_le_bytes());
    put(34, &16u16.to_le_bytes()); // bits
    put(36, b"data");
    put(40, &data.to_le_bytes());
    h
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::tempdir;

    fn sound(path: std::path::PathBuf, rate: f32) -> PreviewSound {
        PreviewSound {
            path,
            arranged: None,
            start: 0.0,
            end: None,
            gain: 1.0,
            pan: 0.0,
            rate,
            pitch: rate,
            fade_in: 0.0,
            end_fade: 0.0,
            fade_in_curve: jq_engine::Curve::LINEAR,
            end_fade_curve: jq_engine::Curve::LINEAR,
            effects: Vec::new(),
        }
    }

    /// A WAV file of `secs` seconds in `dir`: a ramp on the left channel.
    pub(crate) fn write_wav(dir: &std::path::Path, secs: f64) -> std::path::PathBuf {
        let frames = (secs * RATE as f64) as usize;
        let mut bytes = wav_header(frames).to_vec();
        for i in 0..frames {
            let left = ((i % 1000) as i16 - 500) * 20;
            bytes.extend_from_slice(&left.to_le_bytes());
            bytes.extend_from_slice(&0i16.to_le_bytes());
        }
        let path = dir.join(format!("ramp-{secs}.wav"));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn wait_done(render: &Render) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut progress = render.progress();
        while *progress.borrow_and_update() != Progress::Ready(render.len) {
            assert_ne!(*progress.borrow(), Progress::Ended, "ended early");
            assert!(Instant::now() < deadline, "not done in time");
            std::thread::sleep(Duration::from_millis(5));
        }
        render.read(0..render.len).unwrap()
    }

    /// The device's report once it says the preview is done: the render
    /// thread updates it just after the progress (a device hears of bytes
    /// only once they can be read).
    fn report_done(previews: &Previews, client: &str) -> Report {
        let deadline = Instant::now() + Duration::from_secs(20);
        let reports = previews.follow(client);
        loop {
            if let Some(report) = reports.borrow().clone().filter(|report| report.done) {
                return report;
            }
            assert!(Instant::now() < deadline, "no report of the end in time");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_cue_is_rendered_as_a_wav_of_the_known_length() {
        let dir = tempdir("render");
        let path = write_wav(&dir, 0.5);
        let previews = Previews::new(dir.join("previews"));

        let mut half = sound(path.clone(), 0.5);
        (half.start, half.end) = (0.1, Some(0.3));
        let render = previews.start("tablet", half, false).unwrap();
        // 0.2 s of file at half speed: 0.4 s.
        assert_eq!(render.len, HEADER + (0.4 * RATE as f64) as usize * FRAME_BYTES);
        assert!((render.duration - 0.4).abs() < 1e-6);
        let wav = wait_done(&render);
        let report = report_done(&previews, "tablet");
        assert_eq!(
            (report.id.as_str(), report.rendered, report.done),
            (render.id.as_str(), render.duration, true)
        );
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize, render.len - HEADER);
        let samples: Vec<i16> = wav[HEADER..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert!(samples.iter().step_by(2).any(|&s| s.abs() > 1000), "the left channel plays");

        // Slower at the same pitch: through the stretcher.
        let mut stretched = sound(path.clone(), 0.8);
        stretched.pitch = 1.0;
        let wav = wait_done(&previews.start("tablet", stretched, true).unwrap());
        let loud = wav[HEADER..].chunks(4).filter(|f| i16::from_le_bytes([f[0], f[1]]).abs() > 1000).count();
        assert!(loud > RATE as usize / 4, "stretched, it plays too: {loud} frames");

        // A new preview of the device replaces the last one, and its file goes.
        let first = render.path.clone();
        assert!(first.exists());
        let next = previews.start("tablet", sound(path.clone(), 1.0), false).unwrap();
        assert!(previews.get(&render.id).is_none());
        drop(render);
        assert!(!first.exists(), "a dropped preview's file is deleted");
        assert_eq!(previews.get(&next.id).map(|r| r.client.clone()), Some("tablet".into()));
        wait_done(&next);
        previews.sweep(|_| false);
        assert!(previews.get(&next.id).is_none(), "dropped once the device may not preview");

        assert!(previews.start("tablet", sound(dir.join("missing.wav"), 1.0), false).is_err());

        let last = previews.start("phone", sound(path.clone(), 1.0), false).unwrap();
        wait_done(&last);
        drop(last);
        previews.clear();
        assert!(!dir.join("previews").exists(), "the folder goes when the program ends");
        std::fs::create_dir_all(dir.join("previews")).unwrap();
        std::fs::write(dir.join("previews").join("left.wav"), b"x").unwrap();
        let _again = Previews::new(dir.join("previews"));
        assert!(!dir.join("previews").exists(), "left over from a crash: deleted on the next start");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_preview_is_not_idle_while_a_paused_player_keeps_its_download_open() {
        let dir = tempdir("render-paused");
        let previews = Previews::new(dir.join("previews"));
        let render = previews.start("tablet", sound(write_wav(&dir, 0.1), 1.0), false).unwrap();
        let later = Instant::now() + IDLE * 2;
        let (first, second) = (render.reading(), render.reading());
        drop(first);
        assert!(!render.idle(later));
        drop(second);
        assert!(!render.idle(Instant::now()), "asked for until just now");
        assert!(render.idle(later));
        drop((render, previews));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A long file is read while it is rendered, here from a slow disk: each
    /// part is waited for, also what a changed rate or a kept pitch reads
    /// ahead of the output.
    #[test]
    fn a_streamed_file_is_rendered_without_gaps() {
        use jq_engine::stream::{CHUNK_FRAMES, StreamData};

        let dir = tempdir("render-stream");
        const CHUNKS: usize = 4;
        for (rate, pitch) in [(1.0, 1.0), (0.83, 0.83), (3.7, 3.7), (0.8, 1.0), (1.9, 1.0)] {
            let data = Arc::new(StreamData::new(CHUNKS * CHUNK_FRAMES));
            let disk = data.clone();
            let reading = std::thread::spawn(move || {
                for chunk in 0..CHUNKS {
                    std::thread::sleep(Duration::from_millis(150));
                    disk.store(chunk, vec![0.1; CHUNK_FRAMES * 2]);
                }
            });
            let buffer = Arc::new(AudioBuffer::streamed(RATE, data.clone()));
            let sound = PreviewSound { pitch, ..sound(PathBuf::new(), rate) };
            let part = part(&sound, buffer.frames());
            let output = Render::new("tablet", output_frames(&part, rate), &dir, Reports::default()).unwrap();
            render(&Job { render: Arc::new(output), sound, buffer, part, paced: false }).unwrap();
            reading.join().unwrap();
            let missed = data.underruns();
            assert_eq!(missed, 0, "frames played before they were loaded, rate {rate}, pitch {pitch}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The left channel of a rendered WAV.
    fn left(wav: &[u8]) -> Vec<i16> {
        wav[HEADER..].chunks(FRAME_BYTES).map(|f| i16::from_le_bytes([f[0], f[1]])).collect()
    }

    /// The cue's effects ring on after its end, but not without end.
    #[test]
    fn a_cue_is_rendered_with_the_tail_of_its_effects() {
        let dir = tempdir("render-tail");
        let previews = Previews::new(dir.join("previews"));
        let path = write_wav(&dir, 0.5);
        let echoes = |time: f32, feedback: f32, on: bool| {
            let settings =
                jq_engine::EffectKind::Delay { time, feedback, high_cut: 16_000.0, ping_pong: false }
                    .mixed(1.0, 1.0);
            let effects = vec![jq_engine::EffectParams { id: jq_engine::EffectId(1), on, settings }];
            PreviewSound { effects, ..sound(path.clone(), 1.0) }
        };
        let render = |sound| {
            let render = previews.start("tablet", sound, false).unwrap();
            (render.duration, left(&wait_done(&render)))
        };
        let at = |secs: f64| (secs * RATE as f64).round() as usize;
        let peak = |out: &[i16]| out.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        // 0.2 s and ten repeats, each half as loud.
        let (secs, out) = render(echoes(0.2, 0.5, true));
        assert!((secs - (0.5 + 11.0 * 0.2 + TAIL_FADE)).abs() < 0.01, "{secs}");
        assert_eq!(out.len(), at(secs));
        assert!(peak(&out[at(0.51)..at(0.69)]) > 4000);
        assert!(peak(&out[out.len() - at(TAIL_FADE)..]) < 20);
        let (secs, out) = render(echoes(0.4, 0.95, true));
        assert_eq!(secs, 0.5 + 30.0);
        let end = out.len();
        // 0.95 every 0.4 s, up to the engine's fade over the last 5 s.
        let [before, middle, last] =
            [5.4, 2.7, 0.2].map(|secs| f64::from(peak(&out[end - at(secs)..][..at(0.2)])));
        assert!(before > 10.0, "it still rings: {before}");
        assert!((0.1..0.5).contains(&(middle / before)), "{middle} of {before}");
        assert!(last <= 1.0, "faded out there: {last}");
        assert_eq!(render(echoes(0.4, 0.95, false)).0, 0.5, "off, it has none");
        previews.clear();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The preview fades in and out as the cue does: its fade-in from its
    /// start, its end fade up to its end.
    #[test]
    fn a_cue_is_rendered_with_its_fades() {
        let dir = tempdir("render-fades");
        let path = write_wav(&dir, 0.5);
        let previews = Previews::new(dir.join("previews"));
        let faded = PreviewSound { fade_in: 0.1, end_fade: 0.1, ..sound(path, 1.0) };
        let out = left(&wait_done(&previews.start("tablet", faded, false).unwrap()));
        let at = |secs: f64| (secs * RATE as f64).round() as usize;
        let file = |i: usize| f64::from(((i % 1000) as i16 - 500) * 20);
        let loud = |range: std::ops::Range<usize>| range.filter(move |&n| file(n).abs() > 5000.0);
        for n in loud(at(0.0)..at(0.05)).chain(loud(at(0.45)..at(0.49))) {
            assert!(f64::from(out[n]).abs() <= file(n).abs() * 0.55, "frame {n}: {} of {}", out[n], file(n));
        }
        for (n, &sample) in out.iter().enumerate().take(at(0.35)).skip(at(0.15)) {
            assert!((f64::from(sample) - file(n)).abs() < 2.0, "frame {n}: {sample} for {}", file(n));
        }
        previews.clear();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With parts the preview plays the cue's arrangement: its length is
    /// the cue's, each part reads its place in the file, a silence is silent.
    #[test]
    fn a_cue_with_parts_is_rendered_as_arranged() {
        use jq_show::{Part, SoundCue};

        let dir = tempdir("render-parts");
        let path = write_wav(&dir, 0.5);
        let previews = Previews::new(dir.join("previews"));
        let mut cue = SoundCue::new("ramp.wav");
        cue.parts = vec![Part::file(0.1, 0.2), Part::silence(0.05), Part::file(0.3, 0.35).times(2)];
        let arranged = PreviewSound { arranged: Some(Arc::new(cue)), ..sound(path, 1.0) };
        let render = previews.start("tablet", arranged, false).unwrap();
        let at = |secs: f64| (secs * RATE as f64).round() as usize;
        // 0.1 + 0.05 + 2 × 0.05 s, not the file's 0.5 s.
        assert_eq!(render.len, HEADER + at(0.25) * FRAME_BYTES);
        let out = left(&wait_done(&render));

        let file = |i: usize| f64::from(((i % 1000) as i16 - 500) * 20);
        // Each pass (cue frames heard, where it starts in the cue, where in
        // the file), away from the crossfades before each join (5 ms) and the
        // end blend.
        let passes = [
            (at(0.0)..at(0.094), at(0.0), at(0.1)),
            (at(0.151)..at(0.194), at(0.15), at(0.3)),
            (at(0.201)..at(0.23), at(0.2), at(0.3)),
        ];
        for (heard, start, from) in passes {
            for n in heard {
                let want = file(from + n - start);
                assert!((f64::from(out[n]) - want).abs() < 2.0, "cue frame {n}: {} for {want}", out[n]);
            }
        }
        assert!(out[at(0.101)..at(0.144)].iter().all(|&s| s == 0), "the silence");
        drop(render);
        previews.clear();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A long file of `format` in `dir`, streamed when loaded: a WAV ramp,
    /// or a fixture of jq-media's (a compressed format whose decoder needs
    /// preroll after a seek) over and over.
    fn long_file(dir: &Path, format: &str) -> PathBuf {
        if format == "wav" {
            return write_wav(dir, 40.0);
        }
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../jq-media/tests/fixtures/formats");
        let one = std::fs::read(fixtures.join(format)).unwrap();
        let path = dir.join(format!("long-{format}"));
        // Half a second or less each: at least 40 s.
        std::fs::write(&path, one.repeat(160)).unwrap();
        path
    }

    /// Parts scattered over a long, streamed file, backwards and forwards,
    /// are rendered without a frame played before it was loaded, for
    /// uncompressed and compressed files alike: the render thread waits for
    /// the places of the file the arrangement reads, and the reader follows
    /// its route.
    #[test]
    fn parts_of_a_streamed_file_are_rendered_without_gaps() {
        use jq_show::{Part, SoundCue};

        let dir = tempdir("render-stream-parts");
        let mut cue = SoundCue::new("long");
        cue.parts = vec![
            Part::file(35.0, 36.0),
            Part::file(2.0, 3.0),
            Part::file(20.0, 20.5).times(2),
            Part::silence(0.5),
            Part::file(38.0, 39.0),
            Part::file(12.0, 13.0),
        ];
        let cue = Arc::new(cue);
        for format in ["wav", "vbr.mp3", "adts.aac"] {
            let path = long_file(&dir, format);
            let file = Arc::new(jq_media::load(&path, RATE).unwrap());
            assert!(file.stream().is_some(), "{format} is streamed");
            assert!(file.frames() > 39 * RATE as usize, "{format}: {} s", file.frames() / RATE as usize);
            for (rate, pitch) in [(1.0, 1.0), (1.3, 1.0)] {
                let sound = PreviewSound { arranged: Some(cue.clone()), pitch, ..sound(path.clone(), rate) };
                let buffer = sound.buffer(file.clone());
                let part = part(&sound, buffer.frames());
                assert_eq!(part.len(), 5 * RATE as usize + RATE as usize / 2, "{format}: the cue's length");
                let output = Arc::new(
                    Render::new("tablet", output_frames(&part, rate), &dir, Reports::default()).unwrap(),
                );
                let before = file.stream().unwrap().underruns();
                let job = Job { render: output.clone(), sound, buffer, part, paced: false };
                render(&job).unwrap();
                let missed = file.stream().unwrap().underruns() - before;
                assert_eq!(
                    missed, 0,
                    "{format}, rate {rate}, pitch {pitch}: frames played before they were loaded"
                );
                let out = left(&std::fs::read(&output.path).unwrap());
                let loud = |secs: std::ops::Range<f64>| {
                    let at = |s: f64| ((s / f64::from(rate)) * RATE as f64) as usize;
                    out[at(secs.start)..at(secs.end)].iter().filter(|s| s.abs() > 1000).count()
                };
                // Every part plays (the middle of each), the silence does not.
                for part in [0.2..0.8, 1.2..1.8, 2.1..2.4, 2.6..2.9, 3.7..4.3, 4.7..5.3] {
                    assert!(loud(part.clone()) > 1000, "{format}, rate {rate}: part at {part:?} plays");
                }
                assert!(loud(3.1..3.4) == 0, "{format}, rate {rate}: the silence");
                if (format, rate) == ("wav", 1.0) {
                    // The second part reads its own place in the file (the ramp of `write_wav`).
                    let at = |secs: f64| (secs * RATE as f64) as usize;
                    for (n, &sample) in out.iter().enumerate().take(at(1.9)).skip(at(1.1)) {
                        let i = at(2.0) + n - at(1.0);
                        assert_eq!(i32::from(sample), ((i % 1000) as i32 - 500) * 20, "cue frame {n}");
                    }
                }
            }
            drop(file);
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_long_cue_is_cut() {
        let s = sound("x".into(), 1.0);
        let frames = 2 * MAX_SECS as usize * RATE as usize;
        assert_eq!(part(&s, frames).len(), MAX_SECS as usize * RATE as usize);
        let slow = sound("x".into(), 0.5);
        assert_eq!(output_frames(&part(&slow, frames), 0.5), MAX_SECS as usize * RATE as usize);
    }
}
