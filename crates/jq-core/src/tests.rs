use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jq_engine::{AudioBuffer, Curve, EngineConfig, Mixer, engine};
use jq_show::*;

use crate::*;

mod board;
mod busses;
mod chains;
mod cue_storm;
mod devices;
mod ducking;
mod effects;
mod groups;
mod levels;
mod live;
mod load;
mod long_run;
mod loops;
mod mirror;
mod oops;
mod others;
mod playlist;
mod preview;
mod rearranged;
mod standby;
mod stopping;
mod taps;
mod timecode;
mod transport;
mod triggers;

const RATE: u32 = 1000;

/// A new, empty folder, gone with the test.
pub(crate) fn tempdir(name: &str) -> PathBuf {
    jq_testdir::folder(&format!("jq-core-{name}"))
}

/// Loader that makes constant buffers; `len<N>.wav` has N frames, files
/// named `missing*` fail, `panic*` panic. Records every load, with its thread's name.
#[derive(Default)]
struct FakeLoader {
    loads: Mutex<Vec<PathBuf>>,
    /// How each of `loads` was to be held.
    holds: Mutex<Vec<Hold>>,
    threads: Mutex<Vec<Option<String>>>,
    /// `hanging*` files load only while this is free.
    hang: Mutex<()>,
    /// `missing*` files load after all.
    repaired: std::sync::atomic::AtomicBool,
    /// The streams handed out, so a test can play the reader thread.
    streams: Mutex<Vec<Arc<jq_engine::stream::StreamData>>>,
}

impl MediaLoader for FakeLoader {
    fn load(&self, path: &Path, rate: u32, hold: Hold) -> Result<AudioBuffer, jq_i18n::Detail> {
        self.loads.lock().unwrap().push(path.to_owned());
        self.holds.lock().unwrap().push(hold);
        self.threads.lock().unwrap().push(std::thread::current().name().map(Into::into));
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.starts_with("missing") && !self.repaired.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("nicht gefunden".into());
        }
        if name.starts_with("hanging") {
            drop(self.hang.lock());
        }
        assert!(!name.starts_with("panic"), "a decoder bug");
        if name.starts_with("speech") {
            // A second of sound, one of silence, and so on for ten.
            let samples =
                (0..10 * RATE as usize).flat_map(|i| [if i / 1000 % 2 == 0 { 0.5 } else { 0.0 }; 2]);
            return Ok(AudioBuffer::from_interleaved_stereo(rate, samples.collect()));
        }
        if name.starts_with("stream") {
            // Two chunks, only the first loaded (no reader thread).
            let data = Arc::new(jq_engine::stream::StreamData::new(2 * jq_engine::stream::CHUNK_FRAMES));
            data.store(0, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
            self.streams.lock().unwrap().push(data.clone());
            return Ok(AudioBuffer::streamed(rate, data));
        }
        if let Some(secs) = name.strip_prefix("place") {
            // Tells by itself where it is in each second: up to half of full scale.
            let frames = secs.parse::<u32>().unwrap() * rate;
            let samples = (0..frames).flat_map(|i| [(i % rate) as f32 / rate as f32 / 2.0; 2]);
            return Ok(AudioBuffer::from_interleaved_stereo(rate, samples.collect()));
        }
        if let Some(secs) = name.strip_prefix("pulse") {
            // A burst of 30 ms in the middle of each second.
            let frames = secs.parse::<u32>().unwrap() * rate;
            let sample = |i: u32| {
                let at = f64::from(i % rate) / f64::from(rate) - 0.5;
                let tone = (at * 1000.0 * std::f64::consts::TAU).sin() as f32 / 2.0;
                if (0.0..0.03).contains(&at) { tone } else { 0.0 }
            };
            return Ok(AudioBuffer::from_interleaved_stereo(
                rate,
                (0..frames).flat_map(|i| [sample(i); 2]).collect(),
            ));
        }
        let frames: usize =
            name.trim_start_matches("hanging").trim_start_matches("len").parse().unwrap_or(1000);
        Ok(AudioBuffer::from_interleaved_stereo(rate, vec![0.5; frames * 2]))
    }
}

struct Rig {
    runner: Runner,
    mixer: Mixer,
    loader: Arc<FakeLoader>,
    t0: Instant,
    /// Simulated time, advanced together with the rendered audio.
    ms: u64,
}

impl Rig {
    fn new(cues: Vec<Cue>) -> Self {
        Self::with_voices(cues, EngineConfig::new(RATE, 2).max_voices)
    }

    /// An engine playing `max_voices` at most.
    fn with_voices(cues: Vec<Cue>, max_voices: usize) -> Self {
        let config = EngineConfig { max_voices, ..EngineConfig::new(RATE, 2) };
        Self::with(Show { cues, ..Show::default() }, config)
    }

    /// On a machine where a reverb takes this share of real time.
    fn on(show: Show, reverb_cost: f64) -> Self {
        Self::with(show, EngineConfig { reverb_cost, ..EngineConfig::new(RATE, 2) })
    }

    fn with(show: Show, config: EngineConfig) -> Self {
        let config = EngineConfig { report_rate_hz: 100, ..config };
        let (ctl, mixer) = engine(config);
        let loader = Arc::new(FakeLoader::default());
        // Tests that need the GO lockout turn it on.
        let settings = LocalSettings { go_lockout: 0.0, ..LocalSettings::default() };
        let runner = Runner::new(show, PathBuf::from("media"), settings, ctl, loader.clone());
        Self { runner, mixer, loader, t0: Instant::now(), ms: 0 }
    }

    /// Adds busses to the show: a cue on one it does not have plays on the main one.
    fn add_busses(&mut self, ids: &[&str]) {
        let mut show = self.runner.show().clone();
        show.busses.extend(ids.iter().map(|id| Bus::new(*id, *id)));
        self.runner.set_show(show);
    }

    fn now(&self) -> Instant {
        self.t0 + Duration::from_millis(self.ms)
    }

    fn act(&mut self, action: Action) {
        let now = self.now();
        self.runner.handle(action, now);
    }

    /// Renders `ms` milliseconds of audio in 10 ms blocks, ticking in between.
    fn run(&mut self, ms: u64) {
        self.render(ms);
    }

    /// [`Rig::run`]; returns what was heard, interleaved.
    fn render(&mut self, ms: u64) -> Vec<f32> {
        let mut heard = Vec::new();
        let mut out = vec![0.0; 10 * self.mixer.channels()];
        for _ in 0..ms / 10 {
            self.mixer.process(&mut out);
            heard.extend_from_slice(&out);
            self.ms += 10;
            let now = self.now();
            self.runner.tick(now);
        }
        heard
    }

    /// Waits (in real time) until the background loader has armed the cue. Simulated time passes meanwhile, the more the
    /// busier the machine is: with something playing already, or two rigs, use [`Runner::finish_loading`] instead.
    fn wait_armed(&mut self, id: CueId) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.runner.is_armed(id) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            self.run(10);
        }
        assert!(self.runner.is_armed(id), "cue not armed in time");
    }

    fn active(&self) -> Vec<String> {
        let show = self.runner.show();
        self.runner.state(self.now()).active.iter().map(|a| show.cue(a.cue).unwrap().number.clone()).collect()
    }

    fn playhead(&self) -> Option<String> {
        self.runner.playhead_cue().map(|id| self.runner.show().cue(id).unwrap().number.clone())
    }
}

fn sound(number: &str, file: &str) -> Cue {
    let mut c = Cue::new(CueKind::Sound(SoundCue::new(file)));
    c.number = number.into();
    c
}

fn fade(number: &str, targets: Targets, action: VolumeAction, duration: Option<f64>) -> Cue {
    let mut c = Cue::new(CueKind::Volume(VolumeCue {
        targets,
        action,
        volume_db: None,
        duration,
        curve: FadeCurve::LINEAR,
        sends: Vec::new(),
        keep_level: false,
    }));
    c.number = number.into();
    c
}

/// The next cue starts at `at`.
fn with_follow(mut c: Cue, at: FollowWhen) -> Cue {
    c.follow = Follow::new(at);
    c
}

fn edit_sound(rig: &mut Rig, number: &str, f: impl FnOnce(&mut SoundCue)) {
    let mut show = rig.runner.show().clone();
    let cue = show.cues.iter_mut().find(|c| c.number == number).unwrap();
    let CueKind::Sound(s) = &mut cue.kind else { panic!("not a sound cue") };
    f(s);
    rig.runner.set_show(show);
}

fn level_db(rig: &Rig) -> f32 {
    rig.runner.state(rig.now()).active[0].level_db
}

fn vamped(number: &str, file: &str, vamps: &[(f64, f64)], marks: &[f64]) -> Cue {
    let mut c = sound(number, file);
    if let CueKind::Sound(s) = &mut c.kind {
        s.vamps = vamps.iter().map(|&(start, end)| Vamp { start, end }).collect();
        s.marks = Mark::jumps(marks.iter().copied());
    }
    c
}

/// A start/stop cue.
fn control(number: &str, kind: CueKind) -> Cue {
    let mut c = Cue::new(kind);
    c.number = number.into();
    c
}

fn stop_cue(number: &str, targets: Targets) -> Cue {
    control(number, CueKind::StartStop(StartStopCue::new(targets, StartStopAction::Stop)))
}

fn exit_loop(number: &str, target: CueId, mode: ExitMode) -> Cue {
    let mut c = Cue::new(CueKind::ExitLoop(ExitLoopCue {
        targets: Targets::Cues(vec![target]),
        exit: ExitLoop { mode, ..Default::default() },
    }));
    c.number = number.into();
    c
}

fn remaining(rig: &Rig) -> Option<f64> {
    rig.runner.state(rig.now()).active[0].remaining
}

/// A sound cue of one second per pass that loops `times` times.
fn counted(number: &str, times: u32) -> Cue {
    let mut c = sound(number, "len1000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(times);
    }
    c
}

fn wait(number: &str, duration: f64) -> Cue {
    let mut c = Cue::new(CueKind::Wait(WaitCue { duration }));
    c.number = number.into();
    c
}

fn preview_on_main_pair(rig: &mut Rig) {
    let mut settings = rig.runner.settings().clone();
    settings.preview_channel = Some(1);
    rig.runner.set_settings(settings);
}

/// Waits (in real time) until the preview has loaded and started.
fn wait_preview_playing(rig: &mut Rig) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !rig.runner.state(rig.now()).preview.is_some_and(|p| p.playing) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(rig.runner.state(rig.now()).preview.is_some_and(|p| p.playing), "preview not started");
}

fn osc_cue(number: &str, device: Option<&str>, addresses: &[&str]) -> Cue {
    let mut c = Cue::new(CueKind::Osc(OscCue {
        device: device.map(Into::into),
        messages: addresses
            .iter()
            .map(|a| OscMessage { address: (*a).into(), args: vec![OscArg::Int(1)] })
            .collect(),
    }));
    c.number = number.into();
    c
}

fn playlist(number: &str, files: &[&str], gap: f64, looping: bool) -> Cue {
    let mut c = Cue::new(CueKind::Playlist(PlaylistCue {
        gap,
        looping,
        ..PlaylistCue::new(files.iter().map(|f| (*f).into()).collect())
    }));
    c.number = number.into();
    c
}

fn item(rig: &Rig) -> Option<(usize, usize)> {
    rig.runner.state(rig.now()).active.first().and_then(|a| a.item).map(|i| (i.index, i.count))
}

fn shuffled(shuffle: Shuffle, looping: bool) -> Cue {
    let mut list = playlist(
        "1",
        &["len50.wav", "len51.wav", "len52.wav", "len53.wav", "len54.wav", "len55.wav"],
        0.0,
        looping,
    );
    if let CueKind::Playlist(p) = &mut list.kind {
        p.shuffle = shuffle;
    }
    list
}

fn group_cues(group: &Cue) -> &[Cue] {
    match &group.kind {
        CueKind::Group(g) => &g.cues,
        _ => &[],
    }
}

fn group_of(number: &str, mode: GroupMode, cues: Vec<Cue>) -> Cue {
    let mut c = Cue::new(CueKind::Group(GroupCue { mode, cues }));
    c.number = number.into();
    c
}

/// How notices name a cue with a number and no title.
fn number(number: &str) -> CueName {
    CueName { number: number.into(), title: String::new(), trigger_of: None }
}

fn not_armed_warnings(rig: &mut Rig) -> Vec<Notice> {
    rig.runner.take_notices().into_iter().filter(|n| matches!(n, Notice::NotPreloaded { .. })).collect()
}

fn active_state(rig: &Rig, number: &str) -> Option<ActiveState> {
    let show = rig.runner.show();
    rig.runner.state(rig.now()).active.into_iter().find(|a| show.cue(a.cue).unwrap().number == number)
}

fn elapsed(rig: &Rig, number: &str) -> f64 {
    active_state(rig, number).expect("cue not active").elapsed
}

fn id_of(rig: &Rig, number: &str) -> CueId {
    rig.runner.show().all().into_iter().find(|c| c.number == number).unwrap().id
}

fn sorted<T: Ord>(mut items: Vec<T>) -> Vec<T> {
    items.sort();
    items
}

fn with_second(mut c: Cue, mode: SecondTrigger) -> Cue {
    c.second_trigger = mode;
    c
}

fn with_others(mut c: Cue, others: OthersEffect) -> Cue {
    c.others = Some(others);
    c
}

fn effect(effect: OthersAction, fade: f64) -> OthersEffect {
    OthersEffect { effect, fade, ..Default::default() }
}

fn level_of(rig: &Rig, number: &str) -> f32 {
    active_state(rig, number).unwrap().level_db
}

/// What the state says of a cue's fade-out to a stop: what ends, and when.
fn fading_out(rig: &Rig, number: &str) -> Option<(FadeOut, f64)> {
    let a = active_state(rig, number)?;
    Some((a.fading_out?, a.remaining.unwrap()))
}

fn about(found: Option<(FadeOut, f64)>, what: FadeOut, secs: f64) -> bool {
    found.is_some_and(|(is, left)| is == what && (left - secs).abs() < 0.03)
}

// M3: follow points, loop exits, go-to cues, Repeat and the chain display.

fn with_sound(mut c: Cue, f: impl FnOnce(&mut SoundCue)) -> Cue {
    if let CueKind::Sound(s) = &mut c.kind {
        f(s);
    }
    c
}

fn go_to(number: &str, target: Option<CueId>, start: bool) -> Cue {
    let mut c = Cue::new(CueKind::GoTo(GoToCue { target, start }));
    c.number = number.into();
    c
}

fn with_repeat(mut c: Cue, repeat: Repeat, second: SecondTrigger) -> Cue {
    c.repeat = repeat;
    c.second_trigger = second;
    c
}

fn loaded(rig: &Rig, file: &str) -> usize {
    rig.loader.loads.lock().unwrap().iter().filter(|p| p.ends_with(file)).count()
}

fn with_loop_exit(mut c: Cue, of: Option<CueId>) -> Cue {
    c.follow = Follow::new(FollowWhen::LoopExit { of });
    c
}

fn repeat_state(rig: &Rig) -> Option<RepeatState> {
    rig.runner.state(rig.now()).repeat
}

fn following(rig: &Rig) -> Vec<FollowState> {
    rig.runner.state(rig.now()).following
}

// --- M4: control cues -------------------------------------------------------

fn start_cue(number: &str, targets: Targets, from: Option<f64>) -> Cue {
    control(
        number,
        CueKind::StartStop(StartStopCue { from, ..StartStopCue::new(targets, StartStopAction::Start) }),
    )
}

fn pause_cue(number: &str, targets: Targets, action: PauseAction) -> Cue {
    control(number, CueKind::Pause(PauseCue { targets, action }))
}

fn pan_cue(number: &str, targets: Targets, pan: f64, duration: f64) -> Cue {
    control(
        number,
        CueKind::Pan(PanCue { targets, pan, relative: false, duration, curve: FadeCurve::LINEAR }),
    )
}

fn position_cue(number: &str, target: CueId, to: PositionTo) -> Cue {
    control(
        number,
        CueKind::Position(PositionCue { targets: Targets::Cues(vec![target]), to, crossfade_ms: 0.0 }),
    )
}

fn cue_id(rig: &Rig, number: &str) -> CueId {
    rig.runner.show().cues.iter().find(|c| c.number == number).unwrap().id
}

/// GO on the cue `number`.
fn go_on(rig: &mut Rig, number: &str) {
    let id = cue_id(rig, number);
    rig.act(Action::SetPlayhead(id));
    rig.act(Action::Go);
}

/// One output frame (left, right) of what plays now.
fn frame(rig: &mut Rig) -> [f32; 2] {
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    [out[0], out[1]]
}

fn progress(rig: &Rig) -> f32 {
    rig.runner.state(rig.now()).active[0].progress
}

fn paused(rig: &Rig) -> Vec<bool> {
    rig.runner.state(rig.now()).active.iter().map(|a| a.paused).collect()
}

// Rate, pitch and the rate cue (M6).

fn with_speed(mut c: Cue, rate: f64, preserve_pitch: bool, transpose: f64) -> Cue {
    let speed = Speed { rate, preserve_pitch, transpose };
    match &mut c.kind {
        CueKind::Sound(s) => s.speed = speed,
        CueKind::Playlist(p) => p.speed = speed,
        _ => panic!("no speed"),
    }
    c
}

fn rate_cue(number: &str, targets: Targets, rate: Option<f64>, transpose: Option<f64>, duration: f64) -> Cue {
    let relative = false;
    let curve = FadeCurve::LINEAR;
    control(number, CueKind::Rate(RateCue { targets, rate, transpose, relative, duration, curve }))
}

fn disarmed(mut c: Cue) -> Cue {
    c.disarmed = true;
    c
}

/// The lengths of the test files `files` as the session gives them for a load at a time.
fn know_lengths(rig: &mut Rig, files: &[&str]) {
    let lengths = files
        .iter()
        .map(|f| {
            let frames: f64 = f
                .trim_start_matches("hanging")
                .trim_start_matches("len")
                .trim_end_matches(".wav")
                .parse()
                .unwrap();
            (jq_show::paths::resolve(Path::new("media"), f), frames / f64::from(RATE))
        })
        .collect();
    rig.runner.set_file_lengths(lengths);
}

fn load_at(rig: &mut Rig, number: &str, secs: f64, start: bool) {
    let cue = id_of(rig, number);
    let now = rig.now();
    let cue = Some(cue);
    let control = if start { Control::StartAt { cue, secs } } else { Control::LoadAt { cue, secs } };
    rig.runner.control(control, now);
    rig.run(20);
}

// Parts: a sound cue plays its file arranged, everything in cue time.

fn arranged(number: &str, file: &str, parts: Vec<Part>) -> Cue {
    let mut c = sound(number, file);
    if let CueKind::Sound(s) = &mut c.kind {
        s.parts = parts;
    }
    c
}

/// 1.3 s of a 2 s file: its last half second, 0.2 s of silence, its first 0.3 s twice.
fn arrangement() -> Vec<Part> {
    vec![Part::file(1.5, 2.0), Part::silence(0.2), Part::file(0.0, 0.3).times(2)]
}
