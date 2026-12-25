use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jq_engine::{AudioBuffer, Curve, EngineConfig, Mixer, engine};
use jq_show::*;

use crate::*;

mod busses;
mod ducking;
mod live;

const RATE: u32 = 1000;

/// Loader that makes constant buffers; `len<N>.wav` has N frames, files
/// named `missing*` fail, `panic*` panic. Records every load, with its thread.
#[derive(Default)]
struct FakeLoader {
    loads: Mutex<Vec<PathBuf>>,
    /// How each of `loads` was to be held.
    holds: Mutex<Vec<Hold>>,
    threads: Mutex<Vec<std::thread::ThreadId>>,
    /// `missing*` files load after all.
    repaired: std::sync::atomic::AtomicBool,
    /// The streams handed out, so a test can play the reader thread.
    streams: Mutex<Vec<Arc<jq_engine::stream::StreamData>>>,
}

impl MediaLoader for FakeLoader {
    fn load(&self, path: &Path, rate: u32, hold: Hold) -> Result<AudioBuffer, jq_i18n::Detail> {
        self.loads.lock().unwrap().push(path.to_owned());
        self.holds.lock().unwrap().push(hold);
        self.threads.lock().unwrap().push(std::thread::current().id());
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.starts_with("missing") && !self.repaired.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("nicht gefunden".into());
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
        let frames: usize = name.trim_start_matches("len").parse().unwrap_or(1000);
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
        let show = Show { cues, ..Show::default() };
        let config = EngineConfig { report_rate_hz: 100, max_voices, ..EngineConfig::new(RATE, 2) };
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

    /// Waits (in real time) until the background loader has armed the cue.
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

#[test]
fn go_plays_cue_and_advances_playhead() {
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), sound("2", "len200.wav")]);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert!(rig.active().is_empty());
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "past the last cue");
    rig.act(Action::Go);
}

#[test]
fn cues_layer_instead_of_replacing_each_other() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav"), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn auto_continue_starts_next_cue_together() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::Start),
        sound("2", "len500.wav"),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn auto_follow_starts_next_cue_after_end() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len100.wav"), FollowWhen::End), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn the_next_cue_starts_some_time_after_the_end() {
    let after = FollowWhen::AfterEnd { secs: 0.2 };
    let first = || sound("a", "len100.wav");
    let wait = || Cue::new(CueKind::Wait(WaitCue { duration: 0.1 }));
    let list = playlist("1", &["len50.wav", "len50.wav"], 0.0, false);
    for cue in [first(), wait(), list, group_of("1", GroupMode::All, vec![first(), wait()])] {
        let kind = cue.kind.type_name();
        let mut rig = Rig::new(vec![with_follow(cue, after), sound("2", "len500.wav")]);
        rig.act(Action::Go);
        rig.run(80);
        let left = rig.runner.state(rig.now()).following[0].remaining.unwrap();
        assert!((0.2..0.25).contains(&left), "{kind}: the wait counts too: {left}");
        rig.run(160);
        assert!(rig.active().is_empty(), "{kind}: over, the next one waits");
        assert_eq!(rig.runner.state(rig.now()).following.len(), 1, "{kind}");
        rig.run(100);
        assert_eq!(rig.active(), ["2"], "{kind}");
    }
}

#[test]
fn a_wait_after_the_end_is_held_and_cancelled_with_its_cue() {
    let cues = || {
        let first = with_follow(sound("1", "len100.wav"), FollowWhen::AfterEnd { secs: 0.2 });
        vec![first, sound("2", "len500.wav")]
    };
    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::PauseAll);
    rig.run(500);
    assert!(rig.active().is_empty(), "paused");
    rig.act(Action::ResumeAll);
    rig.run(250);
    assert_eq!(rig.active(), ["2"]);

    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::CancelFollow(id_of(&rig, "1")));
    rig.run(500);
    assert!(rig.active().is_empty(), "cancelled");

    // Stopped, the cue starts nothing.
    let mut rig = Rig::new(cues());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(500);
    assert!(rig.active().is_empty());
}

#[test]
fn after_the_end_of_an_instant_cue_counts_from_its_start() {
    let stop = stop_cue("1", Targets::All(AllKeyword::All));
    let next = sound("2", "len500.wav");
    let mut rig = Rig::new(vec![with_follow(stop, FollowWhen::AfterEnd { secs: 0.2 }), next]);
    rig.act(Action::Go);
    rig.run(150);
    assert!(rig.active().is_empty());
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn pre_wait_delays_start() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty());
    assert_eq!(rig.runner.state(rig.now()).waiting.len(), 1);
    rig.run(150);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn fade_cue_fades_and_stops_target() {
    let target = sound("1", "len5000.wav");
    let other = sound("2", "len5000.wav");
    let f = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.1));
    let mut rig = Rig::new(vec![target, other, f]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn linked_fade_cues_each_fade_their_predecessor() {
    let link = Some(jq_show::LinkId::new());
    let previous =
        || fade("", Targets::Previous(PreviousKeyword::Previous), VolumeAction::FadeOut, Some(0.05));
    let (mut f1, mut f2) = (previous(), previous());
    (f1.number, f2.number, f1.link, f2.link) = ("2".into(), "4".into(), link, link);
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        f1,
        sound("3", "len5000.wav"),
        f2,
        sound("5", "len5000.wav"),
    ]);
    // 1, 3 and 5 run; GO on 2 fades out only 1.
    for i in [0, 2, 4] {
        let id = rig.runner.show().cues[i].id;
        rig.act(Action::StartCue(id));
    }
    rig.run(50);
    let second = rig.runner.show().cues[1].id;
    rig.act(Action::StartCue(second));
    rig.run(200);
    assert_eq!(rig.active(), ["3", "5"]);
    let fourth = rig.runner.show().cues[3].id;
    rig.act(Action::StartCue(fourth));
    rig.run(200);
    assert_eq!(rig.active(), ["5"]);
}

#[test]
fn fade_cue_uses_target_fade_time_and_fade_to_keeps_running() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.fade_out = 0.1;
    }
    let mut f = fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeTo, None);
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let state = rig.runner.state(rig.now());
    assert_eq!(state.active.len(), 1);
    assert!((state.active[0].level_db + 20.0).abs() < 0.1, "{}", state.active[0].level_db);
}

#[test]
fn fade_cue_without_running_target_succeeds_and_follows() {
    let mut rig = Rig::new(vec![
        with_follow(stop_cue("1", Targets::Bus { bus: "main".into() }), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    let second = rig.runner.show().cues[1].id;
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn stop_all_cancels_pre_wait_and_follow() {
    let mut waiting = sound("2", "len500.wav");
    waiting.pre_wait = 0.1;
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::End),
        sound("x", "len500.wav"),
        waiting,
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopAll);
    rig.run(400);
    assert!(rig.active().is_empty());
    assert!(rig.runner.state(rig.now()).waiting.is_empty());
}

#[test]
fn fade_all_fades_everything() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::FadeAll);
    rig.run(50);
    assert_eq!(rig.active().len(), 2, "still fading");
    rig.run(100);
    assert!(rig.active().is_empty());
}

#[test]
fn fade_all_and_fade_cue_over_a_time_given() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 10.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let now = rig.now();
    rig.runner.control(Control::FadeCue { cue: id_of(&rig, "1"), time: 0.1 }, now);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["2"], "over the time given, not the FADE ALL time");
    let now = rig.now();
    rig.runner.control(Control::FadeAll { time: 0.1 }, now);
    rig.run(50);
    assert_eq!(rig.active(), ["2"]);
    rig.run(100);
    assert!(rig.active().is_empty());
}

#[test]
fn oops_fades_out_what_the_last_go_started_and_puts_the_playhead_back() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len5000.wav"), FollowWhen::Start),
        sound("3", "len5000.wav"),
        sound("4", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2", "3"]);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "back on the cue of the GO");
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2", "3"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "what an earlier GO started plays on");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2", "3"], "fired again");
}

#[test]
fn reset_show_stops_everything_and_starts_over() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len100.wav"), FollowWhen::End),
        sound("3", "len5000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show);
    let now = rig.now();
    rig.runner.stopwatch("w", StopwatchAction::Start, now);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let id = id_of(&rig, "1");
    rig.runner.control(Control::Volume { cue: id, db: -20.0, fade: 0.0, relative: false }, rig.now());
    rig.act(Action::ResetShow);
    rig.run(200);
    assert!(rig.active().is_empty(), "stopped, and what the chain would start too: {:?}", rig.active());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    let watch = &rig.runner.state(rig.now()).stopwatches[0];
    assert!(!watch.running && watch.elapsed == 0);
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing to take back");
}

#[test]
fn go_and_oops_again_while_an_oops_fades() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_follow(sound("2", "len5000.wav"), FollowWhen::Start),
        sound("3", "len5000.wav"),
        sound("4", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.2, ..rig.runner.settings().clone() });
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(50);
    // GO again while it fades: the whole GO starts anew, its chain too.
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2", "3"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2", "3"], "the new ones are not caught by the first oops' fade");
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    // An oops right after: it takes back the new GO with a fade of its own, not at once.
    rig.act(Action::Oops);
    rig.run(50);
    assert_eq!(rig.active(), ["2", "3"], "fading");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(200);
    assert!(rig.active().is_empty());
}

#[test]
fn a_second_oops_while_it_fades_stops_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { panic_fade: 10.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Oops);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"]);
    rig.act(Action::Oops);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn oops_breaks_off_what_the_go_would_still_start() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::End),
        sound("2", "len5000.wav"),
        sound("3", "len5000.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::Oops);
    rig.run(200);
    assert!(rig.active().is_empty(), "{:?}", rig.active());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::Oops);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing more to take back");
}

#[test]
fn panic_fades_and_a_second_panic_stops_at_once() {
    let cues = ["1", "2", "3"].map(|n| sound(n, "len5000.wav"));
    let mut rig = Rig::new(cues.into());
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.2;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(50);
    assert_eq!(rig.active().len(), 1, "still fading");
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty(), "second panic during the fade");

    // After the fade has ended, a panic fades again.
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(300);
    assert!(rig.active().is_empty());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(50);
    assert_eq!(rig.active().len(), 1, "fades again");
}

#[test]
fn a_panic_after_an_emergency_stop_fades_again() {
    let cues = ["1", "2", "3"].map(|n| sound(n, "len5000.wav"));
    let mut rig = Rig::new(cues.into());
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.2;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty());
    for _ in 0..2 {
        rig.run(500);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Panic);
        rig.run(50);
        assert_eq!(rig.active().len(), 1, "fades, does not stop at once");
        rig.run(300);
        assert!(rig.active().is_empty());
    }
}

#[test]
fn panic_without_fade_time_stops_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.panic_fade = 0.0;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Panic);
    rig.run(20);
    assert!(rig.active().is_empty());
}

#[test]
fn go_lockout_drops_a_second_go_too_soon() {
    let mut rig =
        Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
    // Counted from the last GO taken, not the dropped one.
    rig.run(200);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
}

#[test]
fn go_lockout_leaves_hotkeys_alone() {
    let first = sound("1", "len5000.wav");
    let second = sound("2", "len5000.wav");
    let id = second.id;
    let mut rig = Rig::new(vec![first, second]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.act(Action::StartCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn stop_cue_stops_only_that_cue() {
    let one = sound("1", "len5000.wav");
    let id = one.id;
    let mut rig = Rig::new(vec![one, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::StopCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn broken_cue_reports_error_and_keeps_chain() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "missing.wav"), FollowWhen::End), sound("2", "len500.wav")]);
    let second = rig.runner.show().cues[1].id;
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::CueFailed { cue, .. }] if cue.number == "1"), "{notices:?}");
}

#[test]
fn playhead_moves_and_arms_ahead() {
    let cues: Vec<Cue> = (1..=6).map(|i| sound(&i.to_string(), &format!("len{}.wav", 100 + i))).collect();
    let (third, sixth) = (cues[2].id, cues[5].id);
    let mut rig = Rig::new(cues);
    rig.act(Action::PlayheadNext);
    rig.act(Action::PlayheadNext);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::PlayheadPrev);
    rig.act(Action::SetPlayhead(third));
    rig.wait_armed(third);
    rig.act(Action::Go);
    assert!(rig.runner.take_notices().is_empty(), "GO used the armed buffer");
    rig.wait_armed(sixth);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.iter().filter(|p| p.ends_with("len103.wav")).count(), 1);
}

/// A list with `count` cues of 25 s (200 KB) with hotkeys, far behind the playhead.
fn with_hotkeys(count: usize) -> (Rig, Vec<CueId>) {
    let mut cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    for i in 0..count {
        let mut cue = sound(&format!("h{i}"), &format!("len{}.wav", 25_000 + i));
        cue.hotkey = Some(Chord::new("KeyH", "h"));
        cues.push(cue);
    }
    let ids = cues[10..].iter().map(|cue| cue.id).collect();
    (Rig::new(cues), ids)
}

#[test]
fn cues_with_a_trigger_are_loaded_wherever_the_playhead_is() {
    let (mut rig, ids) = with_hotkeys(2);
    ids.iter().for_each(|&id| rig.wait_armed(id));
    let mut show = rig.runner.show().clone();
    (show.cues[10].hotkey, show.cues[11].hotkey) = (None, None);
    show.cues[11].keep_loaded = true;
    rig.runner.set_show(show);
    assert!(!rig.runner.is_armed(ids[0]), "no longer started directly");
    assert!(rig.runner.is_armed(ids[1]), "kept by hand");
    rig.act(Action::StartCue(ids[1]));
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn what_a_triggered_start_cue_starts_is_loaded_as_well() {
    let target = sound("9", "len900.wav");
    let id = target.id;
    let mut start = start_cue("8", Targets::Cues(vec![id]), None);
    start.hotkey = Some(Chord::new("KeyH", "h"));
    let mut cues: Vec<Cue> = (1..=7).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.extend([start, target]);
    Rig::new(cues).wait_armed(id);
}

#[test]
fn the_memory_limit_keeps_the_first_triggered_cues() {
    let (mut rig, ids) = with_hotkeys(8);
    let mut settings = rig.runner.settings().clone();
    settings.preload_memory_mb = 2;
    rig.runner.set_settings(settings.clone());
    // A file never read needs room for its start (1 MB); so six of 200 KB fit.
    rig.wait_armed(ids[5]);
    assert!(ids[..6].iter().all(|&id| rig.runner.is_armed(id)));
    assert!(!rig.runner.is_armed(ids[7]));
    settings.preload_memory_mb = 64;
    rig.runner.set_settings(settings);
    ids.iter().for_each(|&id| rig.wait_armed(id));
    assert_eq!(rig.runner.preload().left_out, 0);
}

#[test]
fn a_cue_started_before_it_is_loaded_is_not_decoded_first() {
    let mut cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.push(sound("11", "len700.wav"));
    let id = cues[10].id;
    let mut rig = Rig::new(cues);
    rig.act(Action::StartCue(id));
    let (loads, holds) = (rig.loader.loads.lock().unwrap(), rig.loader.holds.lock().unwrap());
    let at = loads.iter().position(|path| path.ends_with("len700.wav")).unwrap();
    assert_eq!(holds[at], Hold::Start);
}

#[test]
fn loop_times_reports_remaining_over_all_passes() {
    let mut c = sound("1", "len1000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(3);
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(500);
    let a = &rig.runner.state(rig.now()).active[0];
    assert!((a.remaining.unwrap() - 2.5).abs() < 0.02, "three passes in all: {:?}", a.remaining);
    assert_eq!(a.pass, Some(PassState { pass: 1, count: Some(3), vamp: None }));
    rig.run(1000);
    assert_eq!(active_state(&rig, "1").unwrap().pass.map(|p| p.pass), Some(2));
    rig.run(1400);
    assert_eq!(rig.active(), ["1"], "still in the third pass");
    rig.run(200);
    assert!(rig.active().is_empty());
}

#[test]
fn a_loop_gap_counts_between_the_passes() {
    // 0.5 s of silence after each pass, or the next pass 0.25 s early.
    for (delay, total) in [(0.5, 2.5), (-0.25, 1.75)] {
        let mut c = counted("1", 2);
        if let CueKind::Sound(s) = &mut c.kind {
            s.loop_gap = delay;
        }
        let mut rig = Rig::new(vec![c]);
        rig.act(Action::Go);
        rig.run(500);
        let a = &rig.runner.state(rig.now()).active[0];
        assert!((a.remaining.unwrap() - (total - 0.5)).abs() < 0.02, "{delay}: {:?}", a.remaining);
        rig.run(((total - 0.5) * 1000.0) as u64 - 100);
        assert_eq!(rig.active(), ["1"], "{delay}: still playing");
        rig.run(200);
        assert!(rig.active().is_empty(), "{delay}: ended");
    }
}

#[test]
fn the_silence_between_passes_counts_down() {
    let mut c = counted("1", 2);
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_gap = 0.5;
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(900);
    assert_eq!(rig.runner.state(rig.now()).active[0].loop_gap, None, "still the first pass");
    rig.run(300);
    let a = &rig.runner.state(rig.now()).active[0];
    let gap = a.loop_gap.expect("in the silence");
    assert!((gap.remaining - 0.3).abs() < 0.03, "{gap:?}");
    assert!((gap.progress - 0.4).abs() < 0.06, "{gap:?}");
    assert_eq!(a.pass.map(|p| p.pass), Some(1), "the next pass is still to come");
    rig.run(400);
    let a = &rig.runner.state(rig.now()).active[0];
    assert_eq!((a.loop_gap, a.pass.map(|p| p.pass)), (None, Some(2)));
}

#[test]
fn a_jump_back_on_the_last_pass_of_a_counted_loop_stays_on_it() {
    let mut c = sound("1", "len1000.wav");
    let id = c.id;
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(3);
    }
    let mut rig = Rig::new(vec![c]);
    let mut settings = rig.runner.settings().clone();
    settings.jump_back = 0.25;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(2500);
    rig.act(Action::JumpBack(id));
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass.map(|p| p.pass), Some(3), "still the last pass");
    assert!((a.remaining.unwrap() - 0.65).abs() < 0.05, "{:?}", a.remaining);
    rig.run(700);
    assert!(rig.active().is_empty(), "ends as shown, not three passes later");
}

#[test]
fn vamp_pass_counts_up_without_an_end() {
    let mut c = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.vamps = vec![Vamp { start: 1.0, end: 1.5 }, Vamp { start: 2.0, end: 3.0 }];
    }
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(active_state(&rig, "1").unwrap().pass, None, "not in a vamp yet");
    rig.run(1300);
    assert_eq!(
        active_state(&rig, "1").unwrap().pass,
        Some(PassState { pass: 2, count: None, vamp: Some(1) })
    );
}

#[test]
fn set_show_keeps_playhead_on_its_cue() {
    let mut rig = Rig::new(vec![sound("1", "len100.wav"), sound("2", "len100.wav")]);
    rig.act(Action::PlayheadNext);
    let mut show = rig.runner.show().clone();
    show.cues.insert(0, sound("0", "len100.wav"));
    rig.runner.set_show(show);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn fade_cue_action_takes_the_time_of_fade_all() {
    let mut one = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut one.kind {
        s.fade_out = 3.0;
    }
    let id = one.id;
    let mut rig = Rig::new(vec![one, sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::FadeCue(id));
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2"], "still fading");
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn fade_cue_reports_progress_until_done() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.2));
    let fade_id = f.id;
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    let state = rig.runner.state(rig.now());
    assert_eq!(state.fading.len(), 1);
    assert_eq!(state.fading[0].cue, fade_id);
    assert!((state.fading[0].progress - 0.5).abs() < 0.01, "{}", state.fading[0].progress);
    assert_eq!(rig.active(), ["1"], "fade cue is not an active cue");
    rig.run(110);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn stop_all_ends_fade_progress() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(1.0));
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StopAll);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn running_cue_is_not_triggered_twice() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(
        !rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })),
        "a GO on a running cue is swallowed silently"
    );
    assert_eq!(rig.playhead(), None, "GO still advances the playhead");
    rig.run(450);
    assert!(rig.active().is_empty());
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"], "can be triggered again once it has ended");
}

#[test]
fn waiting_cue_is_not_triggered_twice() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[0].id));
    rig.act(Action::Go);
    assert_eq!(rig.runner.state(rig.now()).waiting.len(), 1);
    rig.run(200);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn fading_cue_is_not_triggered_twice() {
    let target = sound("1", "len5000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.2));
    let fade_id = f.id;
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::SetPlayhead(fade_id));
    rig.act(Action::Go);
    let state = rig.runner.state(rig.now());
    assert!((state.fading[0].progress - 0.5).abs() < 0.01, "fade was not restarted");
}

#[test]
fn blocked_cue_keeps_auto_continue_chain() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::Start),
        with_follow(sound("2", "len500.wav"), FollowWhen::Start),
        sound("3", "len100.wav"),
    ]);
    let second = rig.runner.show().cues[1].id;
    rig.act(Action::StartCue(second));
    rig.run(50);
    assert_eq!(rig.active(), ["2", "3"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);
    rig.act(Action::Go);
    rig.run(50);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1", "2", "3"]);
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyRunning { cue: number("2") }));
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

#[test]
fn volume_edit_applies_to_running_cue() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = -12.0);
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn volume_edit_keeps_fade_out_running() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.volume_db = -6.0;
    }
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.2));
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = 0.0);
    rig.run(250);
    assert!(rig.active().is_empty());
}

#[test]
fn fade_to_target_stays_absolute_after_volume_edit() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = -6.0);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert!((level_db(&rig) + 20.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn fade_to_on_a_cue_edited_to_silence_is_not_too_loud_later() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = SILENCE_DB);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert!(level_db(&rig) < -100.0, "still silent: {}", level_db(&rig));
    edit_sound(&mut rig, "1", |s| s.volume_db = 0.0);
    rig.run(50);
    assert!((level_db(&rig) + 10.0).abs() < 0.01, "the fade target, not +24 dB: {}", level_db(&rig));
}

#[test]
fn level_limits_cap_and_silence_cue_volumes() {
    let mut loud = sound("1", "len5000.wav");
    let mut quiet = sound("2", "len5000.wav");
    if let (CueKind::Sound(l), CueKind::Sound(q)) = (&mut loud.kind, &mut quiet.kind) {
        l.volume_db = 20.0;
        // At the minimum: silent, whatever the normalization adds.
        (q.volume_db, q.normalize_db) = (-60.0, Some(30.0));
    }
    let mut rig = Rig::new(vec![loud, quiet]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) - 6.0).abs() < 0.01, "capped at +6: {}", level_db(&rig));
    edit_sound(&mut rig, "1", |s| s.volume_db = -70.0);
    rig.act(Action::Go);
    rig.run(50);
    let state = rig.runner.state(rig.now());
    assert!(state.active[1].level_db < -100.0, "{}", state.active[1].level_db);
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    assert!(out.iter().all(|s| s.abs() < 1e-5), "both silent: {out:?}");
}

#[test]
fn decibel_end_fade_falls_evenly_to_the_show_minimum() {
    let mut cue = sound("1", "len3000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.fade_out, s.end_fade, s.curves) = (2.0, true, FadeCurves::both(FadeCurve::DECIBEL));
    }
    let mut rig = Rig::new(vec![cue]);
    let mut show = rig.runner.show().clone();
    show.level_limits.min_db = -40.0;
    rig.runner.set_show(show);
    rig.act(Action::Go);
    // Positions come every 10 ms: the level seen lags by up to one report.
    rig.run(2000);
    assert!((level_db(&rig) + 20.0).abs() < 0.5, "halfway to −40 dB: {}", level_db(&rig));
    rig.run(500);
    assert!((level_db(&rig) + 30.0).abs() < 0.5, "{}", level_db(&rig));
}

#[test]
fn normalization_offset_adds_to_the_volume() {
    let mut cue = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![cue.id]), VolumeAction::FadeTo, Some(0.05));
    if let (CueKind::Sound(s), CueKind::Volume(fc)) = (&mut cue.kind, &mut f.kind) {
        (s.volume_db, s.normalize_db) = (-3.0, Some(-5.0));
        fc.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![cue, f]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 8.0).abs() < 0.01, "{}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) + 15.0).abs() < 0.01, "fade target plus offset: {}", level_db(&rig));
}

#[test]
fn normalizing_a_running_cue_changes_its_level() {
    let mut cue = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -3.0;
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Sound(s)) = show.cue_mut(id).map(|c| &mut c.kind) {
        s.normalize_db = Some(-5.0);
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 8.0).abs() < 0.01, "{}", level_db(&rig));
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Sound(s)) = show.cue_mut(id).map(|c| &mut c.kind) {
        s.normalize_db = None;
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "offset removed: {}", level_db(&rig));
}

#[test]
fn fade_to_below_the_minimum_is_silence() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-65.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "fade to keeps it running");
    assert!(level_db(&rig) < -100.0, "{}", level_db(&rig));
}

#[test]
fn pan_edit_applies_to_running_cue() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.pan = -1.0);
    rig.run(50);
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    assert_eq!(out, [0.5, 0.0]);
}

#[test]
fn live_edit_applies_to_running_cue_until_set_show() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let saved = rig.runner.show().clone();
    rig.act(Action::Go);
    rig.run(50);
    let mut cue = saved.cues[0].clone();
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -12.0;
    }
    assert!(rig.runner.live_edit(cue));
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
    // The committed show (here: the edit given up) replaces the live one.
    rig.runner.set_show(saved);
    rig.run(50);
    assert!(level_db(&rig).abs() < 0.01, "{}", level_db(&rig));
    assert!(!rig.runner.live_edit(sound("2", "len5000.wav")), "no such cue");
}

#[test]
fn live_edit_reaches_running_linked_cues() {
    let link = Some(jq_show::LinkId::new());
    let (mut a, mut b) = (sound("1", "len5000.wav"), sound("2", "len5000.wav"));
    (a.link, b.link) = (link, link);
    let mut rig = Rig::new(vec![a, b]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let mut cue = rig.runner.show().cues[0].clone();
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -12.0;
    }
    assert!(rig.runner.live_edit(cue));
    rig.run(50);
    let levels: Vec<f32> = rig.runner.state(rig.now()).active.iter().map(|a| a.level_db).collect();
    assert_eq!(levels.len(), 2);
    assert!(levels.iter().all(|l| (l + 12.0).abs() < 0.01), "{levels:?}");
}

#[test]
fn idle_only_without_running_or_waiting_cues() {
    let mut waiting = sound("2", "len200.wav");
    waiting.pre_wait = 0.1;
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), waiting]);
    assert!(rig.runner.is_idle());
    rig.act(Action::Go);
    rig.run(10);
    assert!(!rig.runner.is_idle());
    rig.run(300);
    assert!(rig.runner.is_idle());
    rig.act(Action::Go);
    assert!(!rig.runner.is_idle(), "pre-wait counts as busy");
    rig.act(Action::StopAll);
    assert!(rig.runner.is_idle());
}

#[test]
fn fade_cue_ends_with_its_targets() {
    let mut f = fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1.0));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![sound("1", "len200.wav"), f]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.runner.state(rig.now()).fading.len(), 1);
    rig.run(300);
    assert!(rig.runner.state(rig.now()).fading.is_empty(), "nothing left to fade");
    assert!(rig.runner.is_quiet() && !rig.runner.is_lively());
}

#[test]
fn running_wait_cue_keeps_runner_lively() {
    let mut rig = Rig::new(vec![wait("1", 0.5)]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.runner.is_quiet());
    assert!(rig.runner.is_lively(), "the wait cue still runs");
    rig.run(500);
    assert!(!rig.runner.is_lively());
}

#[test]
fn moved_media_dir_arms_from_new_place() {
    let cue = sound("1", "len100.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.wait_armed(id);
    rig.runner.set_media_dir(PathBuf::from("renamed/media"));
    rig.wait_armed(id);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.last().unwrap(), &Path::new("renamed/media").join("len100.wav"));
}

fn vamped(number: &str, file: &str, vamps: &[(f64, f64)], marks: &[f64]) -> Cue {
    let mut c = sound(number, file);
    if let CueKind::Sound(s) = &mut c.kind {
        s.vamps = vamps.iter().map(|&(start, end)| Vamp { start, end }).collect();
        s.marks = marks.to_vec();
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

#[test]
fn exit_loop_cue_releases_vamps_one_after_the_other() {
    let song = vamped("1", "len500.wav", &[(0.1, 0.2), (0.3, 0.4)], &[]);
    let id = song.id;
    let mut rig =
        Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd), exit_loop("3", id, ExitMode::LoopEnd)]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "vamps until left");
    assert!(rig.runner.state(rig.now()).active[0].looping);
    assert_eq!(remaining(&rig), None);

    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "held in vamp 2");
    assert_eq!(remaining(&rig), None);

    rig.act(Action::Go);
    rig.run(20);
    let left = remaining(&rig).expect("known once all vamps are released");
    assert!(left > 0.0 && left <= 0.2, "{left}");
    rig.run(200);
    assert!(rig.active().is_empty());
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn exit_loop_immediate_and_at_mark_leave_early() {
    for (mode, max_ms) in [(ExitMode::Immediate, 120), (ExitMode::NextMark, 220)] {
        // Vamp 0.1–0.4 s, marks every 0.1 s; the rest after the vamp is 0.1 s.
        let song = vamped("1", "len500.wav", &[(0.1, 0.4)], &[0.1, 0.2, 0.3]);
        let id = song.id;
        let mut rig = Rig::new(vec![song, exit_loop("2", id, mode)]);
        rig.act(Action::Go);
        rig.run(150);
        rig.act(Action::Go);
        rig.run(max_ms);
        assert!(rig.active().is_empty(), "{mode:?} still running");
    }
}

#[test]
fn exit_loop_without_running_target_succeeds_and_follows() {
    let song = vamped("1", "len500.wav", &[(0.1, 0.2)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_follow(exit_loop("2", id, ExitMode::LoopEnd), FollowWhen::End),
        sound("3", "len300.wav"),
    ]);
    rig.act(Action::SetPlayhead(rig.runner.show().cues[1].id));
    rig.wait_armed(rig.runner.show().cues[2].id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn endless_loop_can_be_left() {
    let mut song = sound("1", "len200.wav");
    if let CueKind::Sound(s) = &mut song.kind {
        s.loop_mode = Repeat::Forever;
    }
    let id = song.id;
    let mut rig = Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd)]);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::Go);
    rig.run(300);
    assert!(rig.active().is_empty());
}

/// A sound cue of one second per pass that loops `times` times.
fn counted(number: &str, times: u32) -> Cue {
    let mut c = sound(number, "len1000.wav");
    if let CueKind::Sound(s) = &mut c.kind {
        s.loop_mode = Repeat::Times(times);
    }
    c
}

#[test]
fn exit_loop_ends_a_counted_loop_after_the_pass_it_is_on() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![song, exit_loop("2", id, ExitMode::LoopEnd)]);
    rig.act(Action::Go);
    rig.run(1300);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(5), vamp: None }));
    assert!((a.remaining.unwrap() - 3.7).abs() < 0.03, "{:?}", a.remaining);
    rig.act(Action::Go);
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(2), vamp: None }), "now the last pass");
    assert!((a.remaining.unwrap() - 0.6).abs() < 0.03, "{:?}", a.remaining);
    assert!((a.progress - 0.4).abs() < 0.02, "{}", a.progress);
    rig.run(550);
    assert_eq!(rig.active(), ["1"], "the pass plays to its end");
    rig.run(100);
    assert!(rig.active().is_empty(), "not three passes later");
}

#[test]
fn a_counted_loop_left_early_follows_at_its_new_end() {
    // Auto-follow at the end.
    let song = with_follow(counted("1", 5), FollowWhen::End);
    let id = song.id;
    let mut rig = Rig::new(vec![song, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    let follow = rig.runner.state(rig.now()).following;
    assert_eq!(follow.len(), 1);
    assert!((follow[0].remaining.unwrap() - 0.6).abs() < 0.03, "{follow:?}");
    rig.run(550);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"]);

    // Before the end: the near end comes on the pass that is now the last.
    let song = with_follow(counted("1", 5), FollowWhen::BeforeEnd { secs: 0.2 });
    let id = song.id;
    let mut rig = Rig::new(vec![song, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    let follow = rig.runner.state(rig.now()).following;
    assert!((follow[0].remaining.unwrap() - 0.4).abs() < 0.03, "{follow:?}");
    rig.run(350);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn the_loop_exit_of_a_counted_loop_waits_for_the_end_of_its_pass() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::Go);
    rig.run(650);
    assert_eq!(rig.active(), ["1"], "not at the exit");
    rig.run(100);
    assert_eq!(rig.active(), ["3"], "at the end of the pass, when the cue ends");
}

#[test]
fn exit_loop_on_the_last_pass_of_a_counted_loop_leaves_nothing() {
    let song = counted("1", 3);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::Immediate), None),
        sound("3", "len2000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(2300);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "3"], "nothing to leave: the chain goes on at once");
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 3, count: Some(3), vamp: None }));
    assert!((a.remaining.unwrap() - 0.68).abs() < 0.03, "{:?}", a.remaining);
    rig.run(650);
    assert_eq!(sorted(rig.active()), ["1", "3"], "the pass plays on");
    rig.run(50);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn a_jump_back_holds_a_counted_loop_left_early_again() {
    let song = counted("1", 5);
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    let mut settings = rig.runner.settings().clone();
    (settings.jump_back, settings.jump_forward) = (0.5, 0.25);
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::ExitLoopCue(id));
    rig.run(100);
    // Forward the exit stays.
    rig.act(Action::JumpForward(id));
    rig.run(20);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(2), vamp: None }));
    assert!((a.remaining.unwrap() - 0.33).abs() < 0.03, "{:?}", a.remaining);
    // Back the loop holds again, on the pass it is on.
    rig.act(Action::JumpBack(id));
    rig.run(20);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass, Some(PassState { pass: 2, count: Some(5), vamp: None }));
    assert!((a.remaining.unwrap() - 3.81).abs() < 0.05, "{:?}", a.remaining);
    rig.run(3760);
    assert_eq!(rig.active(), ["1"], "the passes it had left");
    rig.run(80);
    assert!(rig.active().is_empty(), "ends as shown");
}

fn wait(number: &str, duration: f64) -> Cue {
    let mut c = Cue::new(CueKind::Wait(WaitCue { duration }));
    c.number = number.into();
    c
}

#[test]
fn wait_cue_delays_the_next_cue_and_shows_progress() {
    let mut rig = Rig::new(vec![with_follow(wait("1", 0.2), FollowWhen::End), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty());
    let fading = rig.runner.state(rig.now()).fading;
    assert_eq!(fading.len(), 1);
    assert!((fading[0].progress - 0.5).abs() < 0.06, "{}", fading[0].progress);
    rig.run(120);
    assert_eq!(rig.active(), ["2"]);
    assert!(rig.runner.state(rig.now()).fading.is_empty());
}

#[test]
fn exclusive_mode_fades_earlier_cues_but_layers_its_own_chain() {
    let mut rig = Rig::new(vec![
        sound("1", "len2000.wav"),
        with_follow(sound("2", "len2000.wav"), FollowWhen::Start),
        sound("3", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["2", "3"], "cue 1 faded out, 2 and 3 started together");
}

#[test]
fn jumps_move_within_the_running_cue() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    (settings.jump_back, settings.jump_forward, settings.jump_end) = (0.25, 0.5, 0.5);
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::JumpEnd(id));
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.48).abs() < 0.05, "{left}");
    rig.act(Action::JumpBack(id));
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.71).abs() < 0.06, "{left}");
    rig.act(Action::JumpForward(id));
    rig.act(Action::JumpForward(id));
    rig.run(20);
    assert!(rig.active().is_empty(), "jumped past the end");
}

#[test]
fn jump_over_a_vamp_counts_as_left() {
    let song = vamped("1", "len3000.wav", &[(0.2, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    let mut settings = rig.runner.settings().clone();
    settings.jump_end = 0.5;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(remaining(&rig), None);
    rig.act(Action::JumpEnd(id));
    rig.run(20);
    assert!(remaining(&rig).is_some());
    rig.run(10_000);
    assert!(rig.active().is_empty());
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

#[test]
fn preview_plays_without_touching_the_show() {
    let first = sound("1", "len300.wav");
    let id = first.id;
    let mut rig = Rig::new(vec![first, sound("2", "len300.wav")]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    assert!(rig.active().is_empty());
    assert!(rig.runner.is_idle());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends by itself");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_preview_sounds_as_the_cue_in_the_show() {
    let mut song = with_speed(sound("1", "len2000.wav"), 50.0, true, 3.0);
    if let CueKind::Sound(s) = &mut song.kind {
        (s.start, s.end, s.pan, s.volume_db) = (0.5, Some(1.5), 2.0, -6.0);
    }
    let (id, other) = (song.id, wait("2", 1.0));
    let other_id = other.id;
    let rig = Rig::new(vec![song, other]);
    let sound = rig.runner.preview_sound(id).unwrap();
    assert_eq!((sound.start, sound.end, sound.pan), (0.5, Some(1.5), 1.0), "pan clamped");
    assert!(sound.path.ends_with("len2000.wav"));
    assert!((sound.gain - jq_engine::db_to_gain(-6.0)).abs() < 1e-4);
    assert_eq!(sound.rate, 0.5);
    assert!((sound.pitch - 2f32.powf(3.0 / 12.0)).abs() < 1e-4, "{}", sound.pitch);
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(48_000, vec![0.0; 96_000 * 2]));
    let voice = sound.voice(buffer, 24_000, 72_000, 2, |d| (d.as_secs_f64() * 48_000.0) as u32);
    assert_eq!(
        (voice.start, voice.end, voice.out, voice.rate),
        (24_000, Some(72_000), jq_engine::VoiceOut::Direct(2), 0.5)
    );
    assert_eq!(voice.end_blend_frames, 480);
    assert!(rig.runner.preview_sound(other_id).is_err(), "not a sound cue");
}

/// The preview's voice has the cue's fades as the show's has them, from the cue's start on (also from inside the
/// fade-in), and its end fade if it ends where the cue does.
#[test]
fn a_preview_fades_as_the_cue_where_it_starts_and_ends_with_it() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end, s.fade_in, s.fade_out, s.end_fade) = (0.5, Some(1.5), 0.2, 0.3, true);
        s.curves = FadeCurves::both(FadeCurve::S_CURVE);
    }
    let id = cue.id;
    let mut other = sound("2", "len2000.wav");
    if let CueKind::Sound(s) = &mut other.kind {
        (s.fade_out, s.end_fade) = (0.3, false);
    }
    let other_id = other.id;
    let rig = Rig::new(vec![cue, other]);
    let no_end_fade = rig.runner.preview_sound(other_id).unwrap();
    assert_eq!(no_end_fade.end_fade, 0.0, "a fade-out only for stopping it");
    let sound = rig.runner.preview_sound(id).unwrap();
    assert_eq!(
        (sound.fade_in, sound.end_fade, sound.fade_in_curve, sound.end_fade_curve),
        (0.2, 0.3, Curve::S, Curve::S)
    );
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![0.0; 2000 * 2]));
    let frames = |d: Duration| (d.as_secs_f64() * f64::from(RATE)).round() as u32;
    let whole = sound.voice(buffer.clone(), 500, 1500, 0, frames);
    assert_eq!(
        (whole.fade_in_frames, whole.end_fade_frames, whole.fade_in_curve, whole.end_fade_curve),
        (200, 300, Curve::S, Curve::S)
    );
    assert_eq!(whole.fade_in_at, 500);
    let inside = sound.voice(buffer.clone(), 600, 1200, 0, frames);
    assert_eq!((inside.fade_in_frames, inside.fade_in_at), (200, 500), "the fade-in at its level there");
    assert_eq!(inside.end_fade_frames, 0, "not to the cue's end");
    let before = sound.voice(buffer.clone(), 300, 1500, 0, frames);
    assert_eq!(
        (before.fade_in_frames, before.end_fade_frames),
        (0, 300),
        "what lies before the start, as it is"
    );
    let past_end = sound.voice(buffer.clone(), 500, 2000, 0, frames);
    assert_eq!((past_end.fade_in_frames, past_end.end_fade_frames), (200, 0), "to the file's end");
    let without = PreviewSound { end: None, ..sound.clone() };
    assert_eq!(
        without.voice(buffer, 1000, 2000, 0, frames).end_fade_frames,
        300,
        "the cue ends with the file"
    );
}

#[test]
fn a_preview_starting_at_the_cue_start_fades_in() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.fade_in = 1.0;
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    let mut out = vec![0.0; 10 * 2];
    rig.mixer.process(&mut out);
    let early = out[0].abs();
    rig.run(800);
    rig.mixer.process(&mut out);
    let later = out[0].abs();
    assert!(later > 0.0 && early < later * 0.5, "fades in: {early} then {later}");
}

#[test]
fn a_vamp_preview_plays_around_the_loop_point_and_stops() {
    let mut cue = sound("1", "len5000.wav");
    let vamp = Vamp { start: 1.0, end: 2.0 };
    if let CueKind::Sound(s) = &mut cue.kind {
        s.vamps = vec![vamp];
    }
    let (id, draft) = match &cue.kind {
        CueKind::Sound(s) => (cue.id, s.clone()),
        _ => unreachable!(),
    };
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_vamp(id, draft, vamp, 0.3);
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!((1.7..1.8).contains(&at), "from before the vamp's end: {at}");
    rig.run(400);
    let at = preview_position(&rig);
    assert!((1.0..1.25).contains(&at), "jumped back to the vamp's start: {at}");
    assert!(rig.active().is_empty(), "the show stays alone");
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "stopped after the vamp's start");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_preview_after_a_vamp_preview_plays_on_past_the_loop_point() {
    let mut cue = sound("1", "len5000.wav");
    let vamp = Vamp { start: 1.0, end: 2.0 };
    if let CueKind::Sound(s) = &mut cue.kind {
        s.vamps = vec![vamp];
    }
    let (id, draft) = match &cue.kind {
        CueKind::Sound(s) => (cue.id, s.clone()),
        _ => unreachable!(),
    };
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_vamp(id, draft.clone(), vamp, 0.3);
    wait_preview_playing(&mut rig);
    rig.runner.preview_draft(id, draft, 3.0, None);
    wait_preview_playing(&mut rig);
    rig.run(1000);
    assert!(rig.runner.state(rig.now()).preview.is_some(), "plays on: no loop point to stop after");
    assert!(preview_position(&rig) > 3.5);
}

#[test]
fn preview_toggles_and_switches_cues() {
    let (a, b) = (sound("1", "len2000.wav"), sound("2", "len2000.wav"));
    let (ida, idb) = (a.id, b.id);
    let mut rig = Rig::new(vec![a, b]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(ida));
    wait_preview_playing(&mut rig);
    rig.act(Action::Preview(idb));
    wait_preview_playing(&mut rig);
    assert_eq!(rig.runner.state(rig.now()).preview.unwrap().cue, idb);
    rig.act(Action::Preview(idb));
    assert!(rig.runner.state(rig.now()).preview.is_none());
    rig.run(20);
    assert_eq!(rig.mixer.active_voices(), 0, "voices stopped");
}

fn preview_position(rig: &Rig) -> f64 {
    rig.runner.state(rig.now()).preview.unwrap().position
}

#[test]
fn preview_at_plays_from_the_position_to_the_file_end() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end) = (0.2, Some(0.5));
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 1.0, None);
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!((1.0..1.1).contains(&at), "{at}");
    rig.run(500);
    let at = preview_position(&rig);
    assert!(at > 1.45, "plays past the cue's end: {at}");
    assert!(rig.active().is_empty(), "the show stays alone");
    rig.run(700);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends at the file's end");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn preview_at_stops_at_the_given_end() {
    let cue = sound("1", "len5000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 1.0, Some(1.3));
    wait_preview_playing(&mut rig);
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ended at 1.3 s");
}

#[test]
fn preview_at_moves_a_playing_preview() {
    let cue = sound("1", "len5000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 3.0, None);
    wait_preview_playing(&mut rig);
    rig.runner.preview_at(id, 0.5, None);
    rig.run(100);
    let at = preview_position(&rig);
    assert!((0.55..0.7).contains(&at), "{at}");
    assert_eq!(rig.mixer.active_voices(), 1, "the same voice moved");
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!(at < 0.1, "the cue's own preview from its start: {at}");
}

#[test]
fn preview_at_waits_for_the_streamed_part() {
    let cue = sound("1", "stream.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    // Second chunk, not loaded.
    rig.runner.preview_at(id, 70.0, None);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(rig.runner.state(rig.now()).preview.is_some_and(|p| !p.playing), "waits instead of silence");
    assert_eq!(rig.mixer.active_voices(), 0);
    rig.runner.preview_at(id, 1.0, None);
    wait_preview_playing(&mut rig);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn preview_needs_an_output() {
    let cue = sound("1", "len300.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Preview(id));
    assert!(rig.runner.state(rig.now()).preview.is_none());
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::NoPreviewOutput | Notice::PreviewPlaceholder]), "{notices:?}");
}

/// The preview output's level is on a preview from its first sample, moves one that plays, and leaves the show alone.
#[test]
fn the_preview_level_moves_only_the_preview() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    (settings.preview_device, settings.preview_level_db) = (Some("Kopfhörer".into()), -6.0);
    rig.runner.set_settings(settings.clone());
    let (ctl, mut headphones) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    rig.runner.set_preview_engine(Some(ctl));
    rig.act(Action::Go);
    rig.run(50);
    let show = rig.render(10)[0];
    assert!(show > 0.0);
    rig.act(Action::Preview(id));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut out = vec![0.0; 2];
    while headphones.active_voices() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
        headphones.process(&mut out);
    }
    let at = |db: f32| show * jq_engine::db_to_gain(db);
    assert!((out[0] - at(-6.0)).abs() < 1e-5, "{} from the first sample", out[0]);
    for (level, heard) in [(3.0, at(3.0)), (jq_show::SILENCE_DB, 0.0)] {
        settings.preview_level_db = level;
        rig.runner.set_settings(settings.clone());
        // Past the smoothing.
        headphones.process(&mut vec![0.0; 100 * 2]);
        headphones.process(&mut out);
        assert!((out[0] - heard).abs() < 1e-5, "{} at {level}", out[0]);
    }
    // One that is tried lies over that of the settings until it is taken back, also when those are set.
    let mut heard = |rig: &mut Rig, level: Option<f64>| {
        rig.runner.hear_preview_level(level);
        rig.runner.set_settings(settings.clone());
        headphones.process(&mut vec![0.0; 100 * 2]);
        headphones.process(&mut out);
        out[0]
    };
    let tried = heard(&mut rig, Some(-12.0));
    assert!((tried - at(-12.0)).abs() < 1e-5, "{tried}");
    assert_eq!(rig.runner.settings().preview_level_db, jq_show::SILENCE_DB);
    assert_eq!(heard(&mut rig, None), 0.0);
    assert_eq!(rig.render(10)[0], show);
}

#[test]
fn preview_plays_on_a_separate_device() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    settings.preview_device = Some("Kopfhörer".into());
    rig.runner.set_settings(settings);
    let (ctl, mut headphones) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    rig.runner.set_preview_engine(Some(ctl));
    rig.act(Action::Preview(id));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut out = vec![0.0; 20];
    while headphones.active_voices() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
        headphones.process(&mut out);
    }
    assert_eq!(headphones.active_voices(), 1, "plays on the preview device");
    assert_eq!(rig.mixer.active_voices(), 0, "nothing on the main device");
    assert!(out.iter().any(|&s| s != 0.0));
}

#[test]
fn start_cue_leaves_the_playhead_alone() {
    let mut rig =
        Rig::new(vec![sound("1", "len300.wav"), sound("2", "len300.wav"), sound("3", "len300.wav")]);
    let third = rig.runner.show().cues[2].id;
    rig.act(Action::StartCue(third));
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

/// Target and packet of each sent OSC message.
type Sent = Vec<(String, Vec<u8>)>;

/// Records OSC packets instead of sending them.
#[derive(Clone, Default)]
struct OscRecorder(Arc<Mutex<Sent>>);

impl osc::OscOut for OscRecorder {
    fn send(&self, target: &str, packet: &[u8]) -> Result<(), jq_i18n::Detail> {
        self.0.lock().unwrap().push((target.into(), packet.to_vec()));
        Ok(())
    }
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

#[test]
fn osc_cue_sends_to_its_device_and_continues() {
    let mut rig = Rig::new(vec![
        with_follow(osc_cue("1", Some("lx"), &["/pb/1/go", "/pb/2/go"]), FollowWhen::Start),
        sound("2", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.devices.push(NetDevice {
        id: "lx".into(),
        name: "Licht".into(),
        host: "10.0.0.5".into(),
        port: 8000,
        template: None,
    });
    rig.runner.set_show(show);
    let recorder = OscRecorder::default();
    rig.runner.set_osc_out(Box::new(recorder.clone()));
    rig.act(Action::Go);
    rig.run(20);
    let sent = recorder.0.lock().unwrap().clone();
    let addresses: Vec<_> = sent.iter().map(|(t, p)| (t.as_str(), osc::decode(p)[0].0.clone())).collect();
    assert_eq!(addresses, [("10.0.0.5:8000", "/pb/1/go".into()), ("10.0.0.5:8000", "/pb/2/go".into())]);
    assert_eq!(rig.active(), ["2"], "light and sound on one GO");
}

#[test]
fn broken_osc_cue_reports_and_keeps_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(osc_cue("1", Some("weg"), &["/go"]), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    rig.runner.set_osc_out(Box::new(OscRecorder::default()));
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(
            n,
            Notice::CueFailed { error: jq_i18n::Detail::RunnerOscDeviceMissing { device }, .. } if device == "weg"
        )),
        "{notices:?}"
    );
}

#[derive(Clone, Default)]
struct MidiRecorder(Arc<Mutex<Vec<Vec<u8>>>>);

impl midi::MidiSink for MidiRecorder {
    fn send(&mut self, _: &CueName, messages: Vec<Vec<u8>>) -> Result<(), jq_i18n::Detail> {
        self.0.lock().unwrap().extend(messages);
        Ok(())
    }
}

#[test]
fn midi_cue_sends_its_messages_and_continues() {
    let mut cue = Cue::new(CueKind::Midi(MidiCue {
        messages: vec![
            MidiMessage::ProgramChange { channel: 0, program: 3 },
            MidiMessage::Msc { device: 127, command: MscCommand::Go, cue: "5".into(), list: String::new() },
        ],
    }));
    cue.number = "1".into();
    let mut rig = Rig::new(vec![with_follow(cue, FollowWhen::Start), sound("2", "len300.wav")]);
    let recorder = MidiRecorder::default();
    rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
    rig.act(Action::Go);
    rig.run(20);
    let sent = recorder.0.lock().unwrap().clone();
    assert_eq!(sent, [vec![0xc0, 3], vec![0xf0, 0x7f, 127, 0x02, 0x7f, 0x01, b'5', 0xf7]]);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn midi_cue_without_output_reports_and_continues() {
    let mut cue =
        Cue::new(CueKind::Midi(MidiCue { messages: vec![MidiMessage::NoteOff { channel: 0, note: 1 }] }));
    cue.number = "1".into();
    let mut rig = Rig::new(vec![with_follow(cue, FollowWhen::Start), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(
            |n| matches!(n, Notice::CueFailed { error, .. } if *error == jq_i18n::Detail::RunnerNoMidiOutput)
        ),
        "{notices:?}"
    );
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

#[test]
fn playlist_plays_its_items_in_turn_then_follows() {
    let mut rig = Rig::new(vec![
        with_follow(playlist("1", &["len200.wav", "len300.wav"], 0.0, false), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(250);
    assert_eq!(item(&rig), Some((1, 2)), "second item started without a gap");
    assert_eq!(rig.active(), ["1"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "auto-follow after the last item");
}

#[test]
fn playlist_gap_and_repeat() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.1, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(150);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::StartCue(id));
    rig.run(10);
    // Swallowed silently (second trigger "ignore").
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(200);
    assert_eq!(item(&rig), Some((0, 2)), "starts over");
}

#[test]
fn playlist_gap_is_reported_with_the_next_item() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.2, true);
    let mut rig = Rig::new(vec![list]);
    let gap = |rig: &Rig| {
        let state = rig.runner.state(rig.now());
        state.gaps.first().map(|g| (g.next.index, g.next.count, g.remaining, g.paused))
    };
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(gap(&rig), None, "playing, not in a gap");
    rig.run(100);
    let (index, count, remaining, paused) = gap(&rig).expect("in the gap");
    assert_eq!((index, count, paused), (1, 2, false));
    assert!(remaining > 0.1 && remaining <= 0.2, "{remaining}");
    rig.act(Action::PauseAll);
    rig.run(500);
    let (_, _, held, paused) = gap(&rig).expect("still in the gap");
    assert!(paused && (held - remaining).abs() < 0.02, "{held} vs {remaining}");
    rig.act(Action::ResumeAll);
    rig.run(250);
    assert_eq!(gap(&rig), None);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(150);
    assert_eq!(gap(&rig).map(|g| g.0), Some(0), "repeating: the first item is next");
}

#[test]
fn stopping_a_playlist_also_ends_its_gap() {
    let list = playlist("1", &["len100.wav", "len100.wav"], 0.2, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list.clone()]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::StopCue(id));
    rig.run(500);
    assert!(rig.active().is_empty());

    let mut rig = Rig::new(vec![list, stop_cue("2", Targets::All(AllKeyword::All))]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    rig.run(500);
    assert!(rig.active().is_empty(), "a stop cue ends the gap too");
}

fn has_next(rig: &Rig) -> bool {
    rig.runner.state(rig.now()).active.first().is_some_and(|a| a.has_next)
}

#[test]
fn next_item_fades_out_then_waits_the_gap() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.1, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.1;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    assert!(has_next(&rig));
    rig.act(Action::NextItem(id));
    rig.run(50);
    assert_eq!(item(&rig), Some((0, 2)), "fading out");
    assert!(!has_next(&rig), "already on its way");
    rig.run(100);
    assert!(rig.active().is_empty(), "in the gap");
    assert_eq!(rig.runner.state(rig.now()).gaps.len(), 1);
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!(level_db(&rig) > -1.0, "the next item plays at its own level");
    assert!(!has_next(&rig), "the last item");
    rig.act(Action::NextItem(id));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "nothing after the last item");
}

#[test]
fn second_trigger_next_item_skips_to_the_next_item() {
    let list = with_second(
        playlist("1", &["len2000.wav", "len2000.wav", "len2000.wav"], 0.5, false),
        SecondTrigger::NextItem,
    );
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::StartCue(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((1, 3)), "a trigger in the gap starts the next item at once");
}

#[test]
fn next_item_without_fade_out_or_gap_goes_on_at_once() {
    let list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!(has_next(&rig), "repeating: the first item follows the last");
    rig.act(Action::NextItem(id));
    rig.run(30);
    assert_eq!(item(&rig), Some((0, 2)), "starts over");
}

#[test]
fn next_item_in_the_gap_starts_it_at_once() {
    let list = playlist("1", &["len100.wav", "len2000.wav", "len2000.wav"], 1.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(200);
    assert!(rig.active().is_empty(), "in the gap");
    rig.act(Action::NextItem(id));
    rig.run(20);
    assert_eq!(item(&rig), Some((1, 3)));
    assert!(rig.runner.state(rig.now()).gaps.is_empty());

    // Paused in the gap: the item starts paused.
    rig.act(Action::NextItem(id));
    rig.run(500);
    assert!(rig.active().is_empty(), "in the second gap");
    rig.act(Action::PauseCue(id));
    rig.act(Action::NextItem(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!(a.item.map(|i| i.index), Some(2));
    assert!(a.paused && a.elapsed == 0.0, "{a:?}");
}

#[test]
fn next_item_while_paused_goes_on_at_once_and_stays_paused_at_its_start() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.5, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.3;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(300);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    assert!(has_next(&rig), "a paused item can go on too");
    rig.act(Action::NextItem(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!(a.item.map(|i| i.index), Some(1), "no fade, no gap");
    assert!(a.paused && a.elapsed == 0.0 && a.progress == 0.0, "{a:?}");
    assert_eq!(rig.active(), ["1"], "the paused item is gone");
    rig.act(Action::ResumeCue(id));
    rig.run(200);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert!(!a.paused && (a.elapsed - 0.2).abs() < 0.03, "plays from its start: {a:?}");
}

#[test]
fn next_item_while_paused_during_its_fade_skips_the_rest() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.5, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.5;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(100);
    rig.act(Action::PauseCue(id));
    assert!(has_next(&rig));
    rig.act(Action::NextItem(id));
    rig.run(50);
    let a = rig.runner.state(rig.now()).active[0].clone();
    assert_eq!((a.item.map(|i| i.index), a.paused), (Some(1), true));
}

#[test]
fn fading_a_playlist_on_its_way_to_the_next_item_ends_it() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.2;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.2, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(50);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    let notices = rig.runner.take_notices();
    assert!(notices.is_empty(), "no warning, the fade ends it: {notices:?}");
    rig.run(400);
    assert!(rig.active().is_empty());
    assert!(rig.runner.state(rig.now()).gaps.is_empty());
}

#[test]
fn next_item_keeps_a_faded_level() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let mut down = fade("2", Targets::Cues(vec![list.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(100);
    assert!((level_db(&rig) + 20.0).abs() < 0.5, "{}", level_db(&rig));
}

#[test]
fn playlist_items_play_with_their_own_normalization() {
    let mut list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        (p.items[0].normalize_db, p.items[1].normalize_db) = (Some(-3.0), Some(-9.0));
    }
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    rig.run(250);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn normalizing_a_running_playlist_changes_the_item_playing() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Playlist(p)) = show.cue_mut(id).map(|c| &mut c.kind) {
        // Only the offset of the item playing counts.
        (p.items[0].normalize_db, p.items[1].normalize_db) = (Some(-3.0), Some(-9.0));
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 2)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn broken_playlist_item_is_skipped() {
    let mut rig = Rig::new(vec![playlist("1", &["missing.wav", "len300.wav"], 0.0, false)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(item(&rig), Some((1, 2)));
    let notices = rig.runner.take_notices();
    assert!(notices.iter().any(|n| matches!(n, Notice::CueFailed { item: Some(1), .. })), "{notices:?}");
}

#[test]
fn a_broken_last_playlist_item_keeps_the_chain() {
    // Without a gap (at once) and with one (by its timer).
    for gap in [0.0, 0.05] {
        let mut rig = Rig::new(vec![
            with_follow(playlist("1", &["len100.wav", "missing.wav"], gap, false), FollowWhen::End),
            sound("2", "len500.wav"),
        ]);
        rig.act(Action::Go);
        rig.run(200);
        assert_eq!(rig.active(), ["2"], "gap {gap}");
        let notices = rig.runner.take_notices();
        assert!(notices.iter().any(|n| matches!(n, Notice::CueFailed { item: Some(2), .. })), "{notices:?}");
    }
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

/// The files the playlist plays (list index), one entry per item, for `ms`.
fn played_files(rig: &mut Rig, ms: u64) -> Vec<usize> {
    let mut files = Vec::new();
    let mut last = None;
    for _ in 0..ms / 10 {
        rig.run(10);
        let now = rig.runner.state(rig.now()).active.first().and_then(|a| a.item).map(|i| (i.index, i.file));
        if now.is_some() && now != last {
            files.extend(now.map(|(_, file)| file));
        }
        last = now;
    }
    files
}

#[test]
fn shuffled_playlist_keeps_its_order_for_all_passes_until_started_again() {
    let list = shuffled(Shuffle::PerStart, true);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.seed_shuffle(1);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 3 * 6 * 80);
    assert!(files.len() >= 18, "{files:?}");
    let pass = files[..6].to_vec();
    assert_eq!(sorted(pass.clone()), [0, 1, 2, 3, 4, 5], "every item once a pass");
    assert_ne!(pass, [0, 1, 2, 3, 4, 5], "shuffled");
    assert_eq!(files[6..12], pass);
    assert_eq!(files[12..18], pass);

    rig.act(Action::StopCue(id));
    rig.run(50);
    rig.act(Action::StartCue(id));
    let again = played_files(&mut rig, 6 * 80);
    assert_eq!(sorted(again[..6].to_vec()), [0, 1, 2, 3, 4, 5]);
    assert_ne!(again[..6], pass, "a new start draws a new order");
}

#[test]
fn shuffled_playlist_reshuffles_every_pass() {
    let mut rig = Rig::new(vec![shuffled(Shuffle::PerPass, true)]);
    rig.runner.seed_shuffle(2);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 4 * 6 * 80);
    assert!(files.len() >= 24, "{files:?}");
    let passes: Vec<Vec<usize>> = files[..24].chunks(6).map(<[usize]>::to_vec).collect();
    for pass in &passes {
        assert_eq!(sorted(pass.clone()), [0, 1, 2, 3, 4, 5]);
    }
    assert!(passes.windows(2).any(|pair| pair[0] != pair[1]), "{passes:?}");
    assert!(files.windows(2).all(|pair| pair[0] != pair[1]), "no item twice in a row: {files:?}");
}

#[test]
fn shuffled_playlist_without_repeat_ends_after_one_pass() {
    let mut rig = Rig::new(vec![
        with_follow(shuffled(Shuffle::PerPass, false), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.runner.seed_shuffle(3);
    rig.act(Action::Go);
    let files = played_files(&mut rig, 6 * 80);
    assert_eq!(sorted(files), [0, 1, 2, 3, 4, 5]);
    rig.run(50);
    assert_eq!(rig.active(), ["2"], "auto-follow after the last item");
}

#[test]
fn shuffled_playlist_arms_the_item_it_starts_with() {
    let mut list = playlist("1", &["len1000.wav", "len1001.wav", "len1002.wav", "len1003.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.shuffle = Shuffle::PerStart;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.seed_shuffle(4);
    rig.wait_armed(id);
    let loaded = rig.loader.loads.lock().unwrap().clone();
    rig.runner.take_notices();
    rig.act(Action::Go);
    rig.run(20);
    let item = rig.runner.state(rig.now()).active.first().and_then(|a| a.item).expect("plays");
    assert_eq!(item.index, 0);
    let file = format!("len{}.wav", 1000 + item.file);
    assert!(loaded.iter().any(|p| p.ends_with(&file)), "{file} armed: {loaded:?}");
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| !matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
}

#[test]
fn streamed_cue_is_armed_only_where_loaded_and_reports_underruns() {
    let mut early = sound("1", "stream.wav");
    let mut late = sound("2", "stream.wav");
    if let (CueKind::Sound(a), CueKind::Sound(b)) = (&mut early.kind, &mut late.kind) {
        a.start = 1.0;
        b.start = 70.0; // chunk 1 at 1000 Hz
    }
    let (early_id, late_id) = (early.id, late.id);
    let mut rig = Rig::new(vec![early, late]);
    rig.runner.set_settings(LocalSettings { underrun_warning: true, ..rig.runner.settings().clone() });
    rig.wait_armed(early_id);
    assert!(!rig.runner.is_armed(late_id), "start chunk not loaded");
    rig.act(Action::StartCue(late_id));
    // The chunk never comes (no reader thread): after the start wait, silence
    // for as long as it plays.
    let silences = |rig: &mut Rig| {
        let notices = rig.runner.take_notices();
        notices.iter().filter(|n| matches!(n, Notice::Underrun { .. })).count()
    };
    rig.run(1000);
    assert!(active_state(&rig, "2").unwrap().loading);
    rig.run(1500);
    assert!(!active_state(&rig, "2").unwrap().loading, "plays after waiting 2 s");
    assert_eq!(silences(&mut rig), 0, "not one warning per tick while the silence lasts");
    rig.run(5000);
    assert_eq!(silences(&mut rig), 1, "a long stretch is reported anyway");
    rig.act(Action::StopCue(late_id));
    rig.run(1000);
    assert_eq!(silences(&mut rig), 1, "the rest once it is over");
    rig.run(1000);
    assert_eq!(silences(&mut rig), 0);
}

#[test]
fn underruns_are_not_reported_by_default() {
    let mut early = sound("1", "stream.wav");
    let mut late = sound("2", "stream.wav");
    if let (CueKind::Sound(a), CueKind::Sound(b)) = (&mut early.kind, &mut late.kind) {
        a.start = 1.0;
        b.start = 70.0;
    }
    let (early_id, late_id) = (early.id, late.id);
    let mut rig = Rig::new(vec![early, late]);
    assert!(!rig.runner.settings().underrun_warning);
    rig.wait_armed(early_id);
    rig.act(Action::StartCue(late_id));
    rig.run(8000);
    rig.act(Action::StopCue(late_id));
    rig.run(2000);
    let notices = rig.runner.take_notices();
    assert!(!notices.iter().any(|n| matches!(n, Notice::Underrun { .. })), "{notices:?}");
    // Turned on later, the silence from before is not reported.
    rig.runner.set_settings(LocalSettings { underrun_warning: true, ..rig.runner.settings().clone() });
    rig.run(1000);
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::Underrun { .. })));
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

#[test]
fn group_starts_all_its_cues_on_one_go() {
    let mut rig = Rig::new(vec![
        group_of(
            "1",
            GroupMode::All,
            vec![
                // Continue settings do not apply inside an all-at-once group.
                with_follow(sound("1a", "len300.wav"), FollowWhen::Start),
                sound("1b", "len300.wav"),
            ],
        ),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1a", "1b"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert!(rig.runner.take_notices().iter().all(|n| !matches!(n, Notice::AlreadyRunning { .. })));
}

#[test]
fn sequence_group_chains_its_cues_and_follows_when_done() {
    let mut rig = Rig::new(vec![
        with_follow(
            group_of(
                "1",
                GroupMode::Sequence,
                vec![with_follow(sound("1a", "len200.wav"), FollowWhen::End), sound("1b", "len200.wav")],
            ),
            FollowWhen::End,
        ),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1a"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1b"], "inside the group, auto-follow chains");
    rig.run(200);
    assert_eq!(rig.active(), ["2"], "the group's own auto-follow after its last cue");
}

#[test]
fn fade_out_on_a_group_ends_its_cues_not_started_yet() {
    let mut waiting = sound("2b", "len2000.wav");
    waiting.pre_wait = 0.5;
    let sequence = group_of(
        "1",
        GroupMode::Sequence,
        vec![with_follow(sound("1a", "len300.wav"), FollowWhen::End), sound("1b", "len2000.wav")],
    );
    let all = group_of("2", GroupMode::All, vec![sound("2a", "len2000.wav"), waiting]);
    let targets = Targets::Cues(vec![sequence.id, all.id]);
    let mut rig = Rig::new(vec![
        with_follow(sequence, FollowWhen::Start),
        all,
        fade("3", targets, VolumeAction::FadeOut, Some(0.1)),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1a", "2a"]);
    rig.act(Action::Go);
    rig.run(600);
    assert!(rig.active().is_empty(), "1b and 2b must not start: {:?}", rig.active());
}

#[test]
fn stopping_or_fading_a_group_reaches_its_cues() {
    let group = group_of("1", GroupMode::All, vec![sound("1a", "len2000.wav"), sound("1b", "len2000.wav")]);
    let id = group.id;
    let mut rig = Rig::new(vec![group.clone()]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::StartCue(id));
    // Swallowed silently (second trigger "ignore").
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::AlreadyRunning { .. })));
    rig.act(Action::StopCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());

    let mut rig =
        Rig::new(vec![group, fade("2", Targets::Cues(vec![id]), VolumeAction::FadeOut, Some(0.05))]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty(), "a fade cue aimed at the group fades its cues");
}

#[test]
fn needed_channels_cover_busses_and_main_preview() {
    let mut settings = LocalSettings::default();
    assert_eq!(settings.needed_channels(), 2);
    settings.set_pair("main", 3);
    assert_eq!(settings.needed_channels(), 4);
    settings.preview_channel = Some(7);
    assert_eq!(settings.needed_channels(), 8, "a preview pair on the main device counts");
    settings.preview_device = Some("other".into());
    assert_eq!(settings.needed_channels(), 4, "a preview on its own device does not");
}

#[test]
fn changed_file_is_read_again_and_running_cue_reported() {
    let mut rig = Rig::new(vec![sound("1", "len500.wav"), sound("2", "len500.wav")]);
    let (first, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    rig.wait_armed(first);
    rig.act(Action::Go);
    rig.run(50);
    let path = PathBuf::from("media").join("len500.wav");
    let loads = |rig: &Rig| rig.loader.loads.lock().unwrap().iter().filter(|p| **p == path).count();
    assert_eq!(loads(&rig), 1);

    // Unchanged: the fake files do not exist, so the watcher sees `None`.
    let missing: Stamps = Arc::new([(path.clone(), None)].into());
    assert!(rig.runner.media_changed(missing.clone()).is_empty());

    let stamp = jq_show::paths::FileStamp { len: 1, modified: None, id: (0, 0, 0, 0) };
    let changed: Stamps = Arc::new([(path.clone(), Some(stamp))].into());
    assert_eq!(rig.runner.media_changed(changed), [first]);
    assert!(!rig.runner.is_armed(second), "the old buffer is dropped");
    // The reload reads a stamp (`None`) other than the watcher's: the watcher
    // is asked to look again, and the file is not read over and over
    // meanwhile; the running cue goes on.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut suspects = Vec::new();
    while suspects.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        rig.run(10);
        suspects = rig.runner.take_suspect_files();
    }
    assert_eq!(suspects, std::slice::from_ref(&path));
    std::thread::sleep(Duration::from_millis(20));
    rig.run(50);
    assert!(rig.runner.take_suspect_files().is_empty(), "asked once");
    assert!(!rig.runner.is_armed(second));
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(loads(&rig), 2);

    // Once the watcher agrees with what was read, the cue is armed again.
    rig.runner.media_changed(missing);
    rig.wait_armed(second);
    assert_eq!(loads(&rig), 3);
}

/// How notices name a cue with a number and no title.
fn number(number: &str) -> CueName {
    CueName { number: number.into(), title: String::new() }
}

fn not_armed_warnings(rig: &mut Rig) -> Vec<Notice> {
    rig.runner.take_notices().into_iter().filter(|n| matches!(n, Notice::NotPreloaded { .. })).collect()
}

#[test]
fn whole_auto_follow_chain_is_armed() {
    let cues: Vec<Cue> = (1..=4)
        .map(|i| with_follow(sound(&i.to_string(), &format!("len{}.wav", 200 + i)), FollowWhen::End))
        .collect();
    let fourth = cues[3].id;
    let mut rig = Rig::new(cues);
    rig.wait_armed(rig.runner.show().cues[2].id);
    rig.act(Action::Go);
    // Past the playhead, the chain still loads what comes in turn.
    rig.wait_armed(fourth);
    rig.run(1000);
    assert_eq!(rig.active(), Vec::<String>::new());
    assert_eq!(not_armed_warnings(&mut rig), []);
    let loads = rig.loader.loads.lock().unwrap();
    assert_eq!(loads.len(), 4, "every file read once: {loads:?}");
}

#[test]
fn direct_start_of_an_unarmed_cue_warns_only_with_the_underrun_warning() {
    for warn in [false, true] {
        let mut cues: Vec<Cue> =
            (1..=4).map(|i| sound(&i.to_string(), &format!("len{}.wav", 200 + i))).collect();
        // Without a trigger it is not kept ready: started by OSC, say.
        let direct = sound("5", "len600.wav");
        let id = direct.id;
        cues.push(direct);
        let mut rig = Rig::new(cues);
        rig.runner.set_settings(LocalSettings { underrun_warning: warn, ..rig.runner.settings().clone() });
        rig.wait_armed(rig.runner.show().cues[2].id);
        assert!(!rig.runner.is_armed(id), "beyond what is armed");
        rig.act(Action::StartCue(id));
        rig.run(100);
        assert_eq!(rig.active(), ["5"]);
        assert_eq!(not_armed_warnings(&mut rig).len(), usize::from(warn), "warning {warn}");
    }
}

#[test]
fn streamed_cue_waits_for_its_start_instead_of_playing_silence() {
    let mut cue = sound("1", "stream.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.start = 70.0; // chunk 1 at 1000 Hz, not read yet
    }
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(500);
    let state = active_state(&rig, "1").expect("running");
    assert!(state.loading);
    assert_eq!(state.elapsed, 0.0, "the clock waits too");
    // The file may have been read twice (armed in the background meanwhile).
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    rig.run(300);
    let state = active_state(&rig, "1").expect("running");
    assert!(!state.loading && state.elapsed > 0.2, "{state:?}");
    assert!(streams.iter().all(|d| d.underruns() == 0), "no silence played");
    assert!(!rig.runner.take_notices().iter().any(|n| matches!(n, Notice::Underrun { .. })));
}

#[test]
fn position_cues_to_come_keep_their_fixed_targets_loaded() {
    let mut cue = sound("1", "stream.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.marks = vec![70.0, 120.0];
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![
        cue,
        position_cue("2", id, PositionTo::Absolute { secs: 100.0 }),
        position_cue("3", id, PositionTo::Mark { index: 2 }),
        // Moves with playback: not hinted.
        position_cue("4", id, PositionTo::NextMark),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    // The stream the cue plays (the file may have been read twice).
    let hints = |rig: &Rig| -> Vec<usize> {
        let streams = rig.loader.streams.lock().unwrap();
        streams.iter().find(|d| d.has_voices()).expect("playing").hints()
    };
    let mut armed = hints(&rig);
    armed.sort_unstable();
    assert_eq!(armed, [100_000, 120_000]);
    rig.act(Action::Go);
    rig.run(500);
    assert_eq!(hints(&rig), [120_000], "the jump done is not kept");
    // Once the jumps are done, nothing is kept for them any more.
    for _ in 0..2 {
        rig.act(Action::Go);
        rig.run(500);
    }
    assert_eq!(rig.playhead(), None);
    assert!(hints(&rig).is_empty());
}

#[test]
fn cue_after_a_following_group_is_armed() {
    let mut rig = Rig::new(vec![
        with_follow(
            group_of(
                "1",
                GroupMode::Sequence,
                vec![with_follow(sound("1a", "len200.wav"), FollowWhen::End), sound("1b", "len201.wav")],
            ),
            FollowWhen::End,
        ),
        sound("2", "len300.wav"),
    ]);
    let (group, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    rig.wait_armed(group);
    rig.act(Action::Go);
    rig.wait_armed(second);
    rig.run(500);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(not_armed_warnings(&mut rig), []);
}

#[test]
fn absurd_times_neither_panic_nor_hang() {
    let mut early = sound("1", "len100.wav");
    early.pre_wait = -5.0;
    let mut late = with_follow(wait("2", 1e300), FollowWhen::Start);
    late.pre_wait = f64::MAX;
    let mut rig = Rig::new(vec![
        with_follow(early, FollowWhen::Start),
        late,
        fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1e300)),
        wait("4", 1e300),
    ]);
    rig.runner.set_settings(LocalSettings { fade_all: 1e300, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "a negative pre-wait is none");
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.act(Action::FadeAll);
    rig.run(20);
    let _ = rig.runner.state(rig.now());
}

#[test]
fn file_being_copied_is_neither_loaded_nor_played_until_done() {
    let mut rig = Rig::new(vec![sound("1", "len100.wav")]);
    let id = rig.runner.show().cues[0].id;
    let path = PathBuf::from("media").join("len100.wav");
    rig.runner.set_importing([path].into());
    rig.run(50);
    rig.act(Action::Go);
    let notices = rig.runner.take_notices();
    assert!(
        matches!(&notices[..], [Notice::CueFailed { error, .. }] if *error == jq_i18n::Detail::RunnerStillCopying),
        "{notices:?}"
    );

    rig.runner.set_importing(Default::default());
    rig.act(Action::SetPlayhead(id));
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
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

#[test]
fn pause_holds_the_cue_and_resume_plays_on() {
    let mut rig = Rig::new(vec![sound("1", "len1000.wav")]);
    let id = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(200);
    let level = level_of(&rig, "1");
    rig.act(Action::PauseCue(id));
    let (at, remaining) = (elapsed(&rig, "1"), active_state(&rig, "1").unwrap().remaining.unwrap());
    rig.run(2000);
    let paused = active_state(&rig, "1").expect("a paused cue stays in the list");
    assert!(paused.paused && rig.runner.state(rig.now()).any_paused);
    assert_eq!((paused.elapsed, paused.remaining), (at, Some(remaining)), "time stands still");
    assert_eq!(paused.level_db, level, "keeps its level");
    rig.act(Action::ResumeCue(id));
    rig.run(100);
    assert!((elapsed(&rig, "1") - at - 0.1).abs() < 0.015);
    assert!(!rig.runner.state(rig.now()).any_paused);
    rig.run(650);
    assert_eq!(rig.active(), ["1"], "plays the rest after the pause");
    rig.run(150);
    assert!(rig.active().is_empty());
}

/// A GO or direct start on a paused cue resumes it, whatever its second trigger.
#[test]
fn go_on_a_paused_cue_resumes_it() {
    for second in [SecondTrigger::Ignore, SecondTrigger::Stop, SecondTrigger::Restart, SecondTrigger::FadeOut]
    {
        for direct in [false, true] {
            let mut c = sound("1", "len1000.wav");
            c.second_trigger = second;
            let mut rig = Rig::new(vec![c]);
            let id = id_of(&rig, "1");
            rig.act(Action::Go);
            rig.run(200);
            rig.act(Action::PauseCue(id));
            rig.run(500);
            if direct {
                rig.act(Action::StartCue(id));
            } else {
                rig.act(Action::SetPlayhead(id));
                rig.act(Action::Go);
            }
            rig.run(100);
            let a = active_state(&rig, "1").expect("still running");
            assert!(!a.paused && (a.elapsed - 0.3).abs() < 0.015, "{second:?}, direct {direct}: {a:?}");
        }
    }
}

/// The GO that resumes a paused cue resumes what its GO started with it: the follow cues of its chain.
#[test]
fn go_on_a_paused_cue_resumes_its_chain() {
    let mut post = with_follow(sound("2", "len1000.wav"), FollowWhen::After { secs: 0.3 });
    post.pre_wait = 0.0;
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        post,
        sound("3", "len1000.wav"),
        sound("4", "len1000.wav"),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(50);
    // The chain is 1, 2 and (0.3 s after 2) 3; the second GO started 4.
    assert_eq!(sorted(rig.active()), ["1", "2", "4"], "4 was started by another GO and stays paused");
    let paused: Vec<bool> = ["1", "2", "4"].iter().map(|n| active_state(&rig, n).unwrap().paused).collect();
    assert_eq!(paused, [false, false, true]);
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2", "4"], "the post-wait of 2 stood while paused");
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["1", "2", "3", "4"], "and then runs out");
}

/// While some of a cue still plays, a GO on it is its second trigger, not a resume.
#[test]
fn go_on_a_partly_paused_cue_is_its_second_trigger() {
    let mut g = group_of("G", GroupMode::All, vec![sound("a", "len1000.wav"), sound("b", "len1000.wav")]);
    g.second_trigger = SecondTrigger::Stop;
    let mut rig = Rig::new(vec![g]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseCue(id_of(&rig, "a")));
    rig.act(Action::StartCue(id_of(&rig, "G")));
    rig.run(20);
    assert!(rig.active().is_empty(), "stopped");
}

#[test]
fn pause_holds_a_pre_wait() {
    let mut c = sound("1", "len500.wav");
    c.pre_wait = 0.2;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(1000);
    let waiting = &rig.runner.state(rig.now()).waiting[0];
    assert!(waiting.paused && (waiting.remaining - 0.1).abs() < 0.015, "{waiting:?}");
    assert!(rig.active().is_empty());
    rig.act(Action::ResumeAll);
    rig.run(60);
    assert!(rig.active().is_empty());
    rig.run(60);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn pause_holds_a_wait_in_a_sequence_and_a_playlist_gap() {
    let mut rig = Rig::new(vec![
        group_of(
            "G",
            GroupMode::Sequence,
            vec![with_follow(wait("w", 0.2), FollowWhen::End), sound("a", "len500.wav")],
        ),
        playlist("P", &["len100.wav", "len100.wav"], 0.1, false),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(rig.active(), [] as [&str; 0], "wait running, playlist in its gap");
    rig.act(Action::PauseAll);
    assert!(rig.runner.state(rig.now()).fading[0].paused);
    rig.run(1000);
    assert!(rig.active().is_empty());
    rig.act(Action::ResumeAll);
    rig.run(30);
    assert!(rig.active().is_empty());
    rig.run(100);
    assert_eq!(sorted(rig.active()), ["P", "a"]);
}

#[test]
fn auto_follow_waits_for_the_resume() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len300.wav"), FollowWhen::End), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::TogglePauseAll);
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::TogglePauseAll);
    rig.run(250);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn toggling_a_group_pauses_all_of_it_while_anything_plays() {
    let mut rig = Rig::new(vec![group_of(
        "G",
        GroupMode::All,
        vec![sound("a", "len1000.wav"), sound("b", "len1000.wav")],
    )]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseCue(id_of(&rig, "a")));
    rig.act(Action::TogglePauseCue(id_of(&rig, "G")));
    let paused = |rig: &Rig| rig.runner.state(rig.now()).active.iter().map(|a| a.paused).collect::<Vec<_>>();
    assert_eq!(paused(&rig), [true, true]);
    rig.act(Action::TogglePauseCue(id_of(&rig, "G")));
    assert_eq!(paused(&rig), [false, false]);
}

#[test]
fn stop_fade_and_panic_end_paused_cues_at_once() {
    for action in [Action::StopAll, Action::FadeAll, Action::Panic] {
        let mut c = sound("2", "len1000.wav");
        c.pre_wait = 0.5;
        let mut rig = Rig::new(vec![sound("1", "len1000.wav"), c]);
        rig.act(Action::Go);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::PauseAll);
        rig.run(50);
        rig.act(action);
        rig.run(20);
        let state = rig.runner.state(rig.now());
        assert!(state.active.is_empty() && state.waiting.is_empty(), "{action:?}");
    }
}

#[test]
fn fade_cue_on_a_paused_cue_applies_at_once() {
    let target = sound("1", "len5000.wav");
    let mut to = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(f) = &mut to.kind {
        f.volume_db = Some(-6.0);
    }
    let stop = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(2.0));
    let mut rig = Rig::new(vec![target, to, stop]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::PauseAll);
    rig.act(Action::Go);
    rig.act(Action::ResumeCue(id_of(&rig, "1")));
    rig.run(50);
    assert!((level_db(&rig) + 6.0).abs() < 0.1, "level set at once: {}", level_db(&rig));
    rig.act(Action::PauseCue(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty(), "fade & stop stops at once");
}

fn with_second(mut c: Cue, mode: SecondTrigger) -> Cue {
    c.second_trigger = mode;
    c
}

#[test]
fn second_trigger_modes() {
    let start = |rig: &mut Rig| {
        let id = id_of(rig, "1");
        rig.act(Action::StartCue(id));
    };
    // Ignore: nothing happens, no warning.
    let mut rig = Rig::new(vec![sound("1", "len1000.wav")]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(100);
    assert!((elapsed(&rig, "1") - 0.2).abs() < 0.015);
    assert!(rig.runner.take_notices().iter().all(|n| !matches!(n, Notice::AlreadyRunning { .. })));

    let mut rig = Rig::new(vec![with_second(sound("1", "len1000.wav"), SecondTrigger::Pause)]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    assert!(active_state(&rig, "1").unwrap().paused);
    start(&mut rig);
    assert!(!active_state(&rig, "1").unwrap().paused);

    let mut rig = Rig::new(vec![with_second(sound("1", "len1000.wav"), SecondTrigger::Stop)]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(20);
    assert!(rig.active().is_empty());

    let mut c = with_second(sound("1", "len1000.wav"), SecondTrigger::FadeOut);
    if let CueKind::Sound(s) = &mut c.kind {
        s.fade_out = 0.2;
    }
    let mut rig = Rig::new(vec![c]);
    start(&mut rig);
    rig.run(100);
    start(&mut rig);
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "still fading");
    // A third trigger breaks the fade off and starts the cue from the top.
    rig.runner.take_notices();
    start(&mut rig);
    rig.run(20);
    assert!(elapsed(&rig, "1") < 0.05, "from the top");
    rig.run(200);
    assert_eq!(rig.active(), ["1"], "the fade is gone");
    assert!((level_db(&rig) - 0.0).abs() < 0.1, "at full level: {}", level_db(&rig));
    assert_eq!(rig.runner.take_notices(), []);

    let mut rig = Rig::new(vec![with_second(
        vamped("1", "len2000.wav", &[(0.1, 0.3)], &[]),
        SecondTrigger::ExitLoop { exit: ExitLoop::default() },
    )]);
    start(&mut rig);
    rig.run(200);
    assert_eq!(remaining(&rig), None);
    start(&mut rig);
    rig.run(20);
    assert!(remaining(&rig).is_some(), "left the vamp");
}

#[test]
fn release_trigger_fires_the_second_trigger_on_release() {
    let held = |mode| {
        let mut c = with_second(sound("1", "len2000.wav"), mode);
        c.release_trigger = true;
        if let CueKind::Sound(s) = &mut c.kind {
            s.fade_out = 0.2;
        }
        let id = c.id;
        (Rig::new(vec![c]), id)
    };
    // Stop: plays while the key is held.
    let (mut rig, id) = held(SecondTrigger::Stop);
    rig.act(Action::StartCue(id));
    rig.run(100);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());
    // Releasing a cue that does not run does nothing.
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert!(rig.active().is_empty());

    // Fade out: ends after its fade-out time; a press meanwhile breaks the
    // fade off and starts again.
    let (mut rig, id) = held(SecondTrigger::FadeOut);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(300);
    assert!(rig.active().is_empty(), "faded out");
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "still fading");
    rig.act(Action::StartCue(id));
    rig.run(300);
    assert_eq!(rig.active(), ["1"], "started again, no fade");
    assert!(elapsed(&rig, "1") < 0.35);

    // Pause: release pauses, the next press (its second trigger) resumes.
    let (mut rig, id) = held(SecondTrigger::Pause);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    assert!(active_state(&rig, "1").unwrap().paused);
    rig.act(Action::StartCue(id));
    assert!(!active_state(&rig, "1").unwrap().paused);

    // Released during its pre-wait: it never starts.
    let mut c = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    (c.release_trigger, c.pre_wait) = (true, 0.2);
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::StartCue(id));
    rig.run(50);
    rig.act(Action::ReleaseCue(id));
    rig.run(300);
    assert!(rig.active().is_empty(), "the pre-wait was broken off");

    // Without the setting a release does nothing.
    let c = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.act(Action::StartCue(id));
    rig.run(100);
    rig.act(Action::ReleaseCue(id));
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_go_on_a_cue_fading_out_starts_it_again() {
    // GO on the playhead after FADE ALL.
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeAll);
    rig.run(100);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(elapsed(&rig, "1") < 0.1, "from the top");
    rig.run(1000);
    assert!(level_db(&rig).abs() < 0.1, "the FADE ALL no longer applies: {}", level_db(&rig));

    // The Fade button on a fading cue is no GO: it still only warns.
    let c = sound("1", "len5000.wav");
    let id = c.id;
    let mut rig = Rig::new(vec![c]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.5, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(id));
    rig.run(100);
    rig.act(Action::FadeCue(id));
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyFading { cue: number("1") }));
    rig.run(500);
    assert!(rig.active().is_empty());

    // A repeat cue fading out: the GO starts it anew, as a pass.
    let mut c = with_second(sound("1", "len5000.wav"), SecondTrigger::FadeOut);
    c.repeat = Repeat::Times(3);
    if let CueKind::Sound(s) = &mut c.kind {
        s.fade_out = 0.5;
    }
    let mut rig = Rig::new(vec![c, sound("2", "len200.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go); // second trigger: fade out
    rig.run(100);
    rig.act(Action::Go); // fading: starts again (pass 2)
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
    assert!(elapsed(&rig, "1") < 0.1);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "pass 2 of 3");
}

#[test]
fn second_trigger_restart_starts_over_without_the_old_follow() {
    let mut rig = Rig::new(vec![
        with_follow(with_second(sound("1", "len300.wav"), SecondTrigger::Restart), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    let id = id_of(&rig, "1");
    rig.act(Action::StartCue(id));
    rig.run(200);
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(elapsed(&rig, "1") < 0.07, "started again");
    rig.run(150);
    assert_eq!(rig.active(), ["1"], "the old run's follow is gone");
    rig.run(150);
    assert_eq!(rig.active(), ["2"], "the new run follows");
}

#[test]
fn second_trigger_by_go_on_the_playhead_and_not_by_auto_continue() {
    let mut rig = Rig::new(vec![
        with_follow(sound("0", "len100.wav"), FollowWhen::Start),
        with_second(sound("1", "len1000.wav"), SecondTrigger::Stop),
        sound("2", "len1000.wav"),
    ]);
    let id = id_of(&rig, "1");
    rig.act(Action::StartCue(id));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(sorted(rig.active()), ["0", "1"], "auto-continue does not stop it");
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyRunning { cue: number("1") }));
    rig.act(Action::SetPlayhead(id));
    rig.act(Action::Go);
    rig.run(100);
    assert!(rig.active().is_empty(), "GO on the playhead stops it");
    assert_eq!(rig.playhead().as_deref(), Some("2"), "and the playhead moves on");
}

#[test]
fn exit_loop_cue_can_leave_all_vamps_at_once() {
    let song = vamped("1", "len3000.wav", &[(0.1, 0.3), (0.5, 0.7)], &[]);
    let id = song.id;
    let mut d = exit_loop("2", id, ExitMode::LoopEnd);
    if let CueKind::ExitLoop(d) = &mut d.kind {
        d.exit.level = LoopLevel::All;
    }
    let mut rig = Rig::new(vec![song, d]);
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::Go);
    rig.run(500);
    assert!(remaining(&rig).is_some(), "out of both vamps");
    rig.run(2400);
    assert!(rig.active().is_empty());
}

fn with_others(mut c: Cue, others: OthersEffect) -> Cue {
    c.others = Some(others);
    c
}

fn effect(effect: OthersAction, fade: f64) -> OthersEffect {
    OthersEffect { effect, fade, ..Default::default() }
}

#[test]
fn the_shows_exclusive_mode_acts_only_while_on() {
    for on in [false, true] {
        let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
        let mut show = rig.runner.show().clone();
        show.exclusive = Exclusive { on, fade: 0.1, ..Default::default() };
        rig.runner.set_show(show);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Go);
        rig.run(200);
        let playing: &[&str] = if on { &["2"] } else { &["1", "2"] };
        assert_eq!(sorted(rig.active()), playing, "on: {on}");
    }
}

#[test]
fn a_cue_of_its_own_overrides_the_shows_exclusive_mode() {
    let mut rig = Rig::new(vec![
        sound("1", "len2000.wav"),
        with_others(sound("2", "len2000.wav"), effect(OthersAction::None, 0.1)),
        sound("3", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(sorted(rig.active()), ["1", "2"], "cue 2 layers");
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn exclusive_cue_acts_when_it_starts_and_on_its_bus_only() {
    let mut late = with_others(
        sound("3", "len2000.wav"),
        OthersEffect { scope: OthersScope::Bus, ..effect(OthersAction::FadeOut, 0.1) },
    );
    late.pre_wait = 0.3;
    let mut aux = sound("2", "len2000.wav");
    if let CueKind::Sound(s) = &mut aux.kind {
        s.busses = vec![BusSend::new("aux")];
    }
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), aux, late]);
    rig.add_busses(&["aux"]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(250);
    assert_eq!(sorted(rig.active()), ["1", "2"], "nothing before the pre-wait");
    rig.run(250);
    assert_eq!(sorted(rig.active()), ["2", "3"], "cue 1 on the same bus faded out");
}

fn level_of(rig: &Rig, number: &str) -> f32 {
    active_state(rig, number).unwrap().level_db
}

#[test]
fn ducking_lowers_the_others_strongest_wins_and_comes_back() {
    let duck = |n: &str, file: &str, db: f64| {
        with_others(sound(n, file), OthersEffect { duck_db: db, ..effect(OthersAction::Duck, 0.05) })
    };
    let mut rig = Rig::new(vec![
        sound("1", "len3000.wav"),
        duck("2", "len1000.wav", -6.0),
        duck("3", "len400.wav", -12.0),
        sound("4", "len1000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 6.0).abs() < 0.1, "{}", level_of(&rig, "1"));
    assert!(level_of(&rig, "2").abs() < 0.1, "the ducking cue itself plays on");
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 12.0).abs() < 0.1, "strongest wins");
    assert!((level_of(&rig, "2") + 12.0).abs() < 0.1, "2 runs, so 3 ducks it too");
    assert!(level_of(&rig, "3").abs() < 0.1, "but not the other way round");
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "4") + 12.0).abs() < 0.1, "a cue started later is ducked as well");
    rig.run(300);
    assert!((level_of(&rig, "1") + 6.0).abs() < 0.1, "3 ended: back to 2's duck");
    assert!((level_of(&rig, "4") + 6.0).abs() < 0.1);
    rig.run(700);
    assert!(level_of(&rig, "1").abs() < 0.1, "all ducks ended");
}

#[test]
fn a_single_cue_fades_out_as_fade_all_does() {
    let own = |number: &str, fade_out: f64| {
        let mut cue = sound(number, "len5000.wav");
        if let CueKind::Sound(s) = &mut cue.kind {
            (s.fade_out, s.curves.fade_out) = (fade_out, FadeCurve::DECIBEL);
        }
        cue
    };
    let half_way = |fade: &[&dyn Fn(&Rig) -> Action]| {
        let mut rig = Rig::new(vec![own("1", 2.0), own("2", 0.0)]);
        let fade_all_curve = FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn);
        let settings = LocalSettings { fade_all: 0.4, fade_all_curve, ..rig.runner.settings().clone() };
        rig.runner.set_settings(settings);
        rig.act(Action::Go);
        rig.act(Action::Go);
        rig.run(100);
        for action in fade {
            let action = action(&rig);
            rig.act(action);
        }
        rig.run(200);
        let floor = rig.runner.show().level_limits.min_db as f32;
        let shares = [level_of(&rig, "1") / floor, level_of(&rig, "2") / floor];
        rig.run(500);
        assert!(rig.active().is_empty());
        shares.map(|share| (share * 20.0).round() / 20.0)
    };
    let each = |number: &'static str| move |rig: &Rig| Action::FadeCue(id_of(rig, number));
    assert_eq!(half_way(&[&each("1"), &each("2")]), [0.25, 0.25], "not as their own fade-outs");
    assert_eq!(half_way(&[&|_| Action::FadeAll]), [0.25, 0.25], "FADE ALL is one fade");
}

#[test]
fn ducking_moves_by_its_curve_and_comes_back_the_same_way() {
    let curve = Some(FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn));
    let others = OthersEffect { duck_db: -20.0, curve, ..effect(OthersAction::Duck, 0.4) };
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), with_others(sound("2", "len1000.wav"), others)]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let down = level_of(&rig, "1");
    assert!((down + 5.0).abs() < 0.5, "a quarter of the way after half the time: {down}");
    rig.run(1000);
    let up = level_of(&rig, "1");
    assert!((up + 5.0).abs() < 1.0, "and back through the same level: {up}");
    rig.run(400);
    assert!(level_of(&rig, "1").abs() < 0.1);
}

#[test]
fn a_fade_to_on_a_ducked_cue_keeps_the_duck() {
    let target = sound("1", "len3000.wav");
    let mut to = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut to.kind {
        f.volume_db = Some(-3.0);
    }
    let ducker = with_others(
        sound("2", "len2000.wav"),
        OthersEffect { duck_db: -10.0, ..effect(OthersAction::Duck, 0.05) },
    );
    let mut rig = Rig::new(vec![target, ducker, to]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 13.0).abs() < 0.1, "{}", level_of(&rig, "1"));
}

#[test]
fn pausing_a_fade_cue_holds_its_fade() {
    let target = sound("1", "len5000.wav");
    let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4));
    let mut rig = Rig::new(vec![target, out]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let fade_id = id_of(&rig, "2");
    rig.act(Action::PauseCue(fade_id));
    rig.run(20);
    let level = level_of(&rig, "1");
    rig.run(1000);
    assert_eq!(rig.active(), ["1"], "the target plays on");
    assert!(!active_state(&rig, "1").unwrap().paused);
    assert!((level_of(&rig, "1") - level).abs() < 0.01, "at the level the fade was held at");
    assert!(rig.runner.state(rig.now()).fading[0].paused);
    rig.act(Action::ResumeCue(fade_id));
    rig.run(250);
    assert!(rig.active().is_empty(), "the fade goes on and stops it");
}

/// What the state says of a cue's fade-out to a stop: what ends, and when.
fn fading_out(rig: &Rig, number: &str) -> Option<(FadeOut, f64)> {
    let a = active_state(rig, number)?;
    Some((a.fading_out?, a.remaining.unwrap()))
}

fn about(found: Option<(FadeOut, f64)>, what: FadeOut, secs: f64) -> bool {
    found.is_some_and(|(is, left)| is == what && (left - secs).abs() < 0.03)
}

#[test]
fn a_fade_out_to_a_stop_shows_when_it_ends_the_cue() {
    let forever = || with_sound(sound("1", "len5000.wav"), |s| s.loop_mode = Repeat::Forever);
    // Whatever starts it.
    type Start = fn(&mut Rig);
    let started: [(&str, Start); 4] = [
        ("fade", |rig| rig.act(Action::FadeCue(id_of(rig, "1")))),
        ("fade all", |rig| rig.act(Action::FadeAll)),
        ("panic", |rig| rig.act(Action::Panic)),
        ("volume cue or exclusive", |rig| rig.act(Action::Go)),
    ];
    for exclusive in [false, true] {
        for (name, start) in started {
            let target = forever();
            let mut second = match exclusive {
                true => sound("2", "len5000.wav"),
                false => fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4)),
            };
            if exclusive {
                second.others = Some(effect(OthersAction::FadeOut, 0.4));
            }
            let mut rig = Rig::new(vec![target, second]);
            let mut settings = rig.runner.settings().clone();
            (settings.fade_all, settings.panic_fade) = (0.4, 0.4);
            rig.runner.set_settings(settings);
            rig.act(Action::Go);
            rig.run(100);
            let before = active_state(&rig, "1").unwrap();
            assert_eq!((before.fading_out, before.remaining), (None, None), "{name}");
            start(&mut rig);
            rig.run(100);
            let found = fading_out(&rig, "1");
            assert!(about(found, FadeOut::Stop, 0.3), "{name}: {found:?}");
            rig.run(350);
            assert!(active_state(&rig, "1").is_none(), "{name}: over when it said");
        }
    }
}

#[test]
fn the_time_left_of_a_fade_out_stands_while_paused_and_ends_with_the_file() {
    let target = sound("1", "len1000.wav");
    let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.5));
    let mut rig = Rig::new(vec![target, out]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    // The cue, the volume cue, and both at once.
    let (cue, by) = (id_of(&rig, "1"), id_of(&rig, "2"));
    rig.act(Action::PauseCue(cue));
    rig.run(200);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.4), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::PauseCue(by));
    rig.act(Action::ResumeCue(cue));
    rig.run(200);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.4), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::ResumeCue(by));
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
    // Stopping the volume cue keeps the cue: no word of an end any more.
    rig.act(Action::StopCue(by));
    rig.run(50);
    assert_eq!(active_state(&rig, "1").unwrap().fading_out, None);

    // The file ends before the fade.
    let mut rig = Rig::new(vec![sound("1", "len500.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 5.0;
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeAll);
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
}

#[test]
fn a_fade_to_the_next_item_ends_only_the_item_unless_the_playlist_is_faded() {
    let mut list = playlist("1", &["len2000.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.fade_out = 0.4;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.4, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::NextItem(id));
    rig.run(100);
    assert!(about(fading_out(&rig, "1"), FadeOut::NextItem, 0.3), "{:?}", fading_out(&rig, "1"));
    rig.act(Action::FadeCue(id));
    assert!(about(fading_out(&rig, "1"), FadeOut::Stop, 0.3), "{:?}", fading_out(&rig, "1"));
}

#[test]
fn keeping_a_cue_breaks_its_fade_out_off_and_brings_its_level_back() {
    let started: [fn(&mut Rig); 3] = [
        |rig| rig.act(Action::FadeCue(id_of(rig, "1"))),
        |rig| rig.act(Action::Panic),
        // The volume cue.
        |rig| rig.act(Action::Go),
    ];
    for start in started {
        let target = sound("1", "len5000.wav");
        let out = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(0.4));
        let mut rig = Rig::new(vec![target, out]);
        let mut settings = rig.runner.settings().clone();
        (settings.fade_all, settings.panic_fade) = (0.4, 0.4);
        rig.runner.set_settings(settings);
        rig.act(Action::Go);
        rig.run(50);
        let id = id_of(&rig, "1");
        // The level a volume cue or remote control set is the one it comes back to.
        rig.runner.control(Control::Volume { cue: id, db: -6.0, fade: 0.0, relative: false }, rig.now());
        rig.run(50);
        start(&mut rig);
        rig.run(200);
        assert!(level_of(&rig, "1") < -6.5, "{}", level_of(&rig, "1"));
        rig.act(Action::KeepCue(id));
        assert_eq!(active_state(&rig, "1").unwrap().fading_out, None);
        rig.run(1000);
        assert_eq!(rig.active(), ["1"]);
        assert!((level_of(&rig, "1") + 6.0).abs() < 0.05, "{}", level_of(&rig, "1"));
        assert!(rig.runner.state(rig.now()).fading.is_empty(), "nothing left to the volume cue");
        // A panic fades it again, as after a GO.
        rig.act(Action::Panic);
        rig.run(100);
        assert_eq!(rig.active(), ["1"]);
    }
}

#[test]
fn keeping_a_paused_cue_leaves_it_paused_and_one_not_fading_alone() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let id = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::KeepCue(id));
    rig.act(Action::FadeCue(id));
    rig.run(200);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    rig.act(Action::KeepCue(id));
    rig.run(50);
    assert!(active_state(&rig, "1").unwrap().paused);
    rig.act(Action::ResumeCue(id));
    rig.run(100);
    assert!(level_of(&rig, "1").abs() < 0.05, "{}", level_of(&rig, "1"));
}

#[test]
fn a_kept_playlist_goes_on_with_its_items() {
    let mut list = playlist("1", &["len1000.wav", "len1000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        (p.fade_out, p.shuffle) = (0.4, Shuffle::PerStart);
    }
    let id = list.id;
    let keep: [fn(&mut Rig, CueId); 2] =
        [|rig, id| rig.act(Action::FadeCue(id)), |rig, _| rig.act(Action::FadeAll)];
    for fade_out in keep {
        let mut rig = Rig::new(vec![list.clone()]);
        rig.act(Action::Go);
        rig.run(100);
        let first = active_state(&rig, "1").unwrap().item.unwrap();
        fade_out(&mut rig, id);
        rig.run(100);
        rig.act(Action::KeepCue(id));
        assert!(has_next(&rig));
        rig.run(1000);
        let second = active_state(&rig, "1").unwrap().item.unwrap();
        assert_eq!((second.index, second.file), (1, 1 - first.file), "in the order drawn");
    }
}

#[test]
fn a_cue_kept_from_an_exclusive_one_fades_out_for_the_next() {
    // By the fade button, or by stopping a volume cue that took the fade over.
    for by_volume_cue in [false, true] {
        let first = sound("1", "len5000.wav");
        let out = fade("3", Targets::Cues(vec![first.id]), VolumeAction::FadeOut, Some(0.4));
        let exclusive =
            |number| with_others(sound(number, "len5000.wav"), effect(OthersAction::FadeOut, 0.4));
        let mut rig = Rig::new(vec![first, exclusive("2"), out, exclusive("4")]);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Go);
        rig.run(100);
        if by_volume_cue {
            rig.act(Action::Go);
            rig.run(100);
            rig.act(Action::StopCue(id_of(&rig, "3")));
        } else {
            rig.act(Action::KeepCue(id_of(&rig, "1")));
            rig.act(Action::PlayheadNext);
        }
        rig.run(600);
        assert!(active_state(&rig, "1").is_some());
        rig.act(Action::Go);
        rig.run(600);
        assert_eq!(rig.active(), ["4"], "by the volume cue: {by_volume_cue}");
    }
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

#[test]
fn post_wait_starts_the_next_cue_after_its_time_even_past_the_end() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::After { secs: 0.3 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "the chain is skipped");
    rig.run(280);
    assert!(rig.active().is_empty());
    rig.run(30);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn post_wait_stands_still_while_its_cue_is_paused() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.5 }),
        sound("2", "len500.wav"),
    ]);
    let first = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::PauseCue(first));
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ResumeCue(first));
    rig.run(290);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn stopping_a_cue_ends_its_post_wait() {
    for stop in [Action::StopCue, Action::FadeCue] {
        let mut rig = Rig::new(vec![
            with_follow(sound("1", "len2000.wav"), FollowWhen::After { secs: 0.3 }),
            sound("2", "len500.wav"),
        ]);
        rig.act(Action::Go);
        rig.run(100);
        rig.act(stop(id_of(&rig, "1")));
        rig.run(500);
        assert!(!rig.active().contains(&"2".to_string()));
    }
}

#[test]
fn after_the_fade_in_waits_for_it_and_its_pause() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len2000.wav"), FollowWhen::AfterFadeIn),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(10);
    assert_eq!(sorted(rig.active()), ["1", "2"], "without a fade-in at once");

    let mut rig = Rig::new(vec![
        with_follow(with_sound(sound("1", "len2000.wav"), |s| s.fade_in = 0.2), FollowWhen::AfterFadeIn),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::ResumeAll);
    rig.run(90);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn every_point_works_with_a_playlist_a_group_and_a_wait_cue() {
    let points = [FollowWhen::Start, FollowWhen::After { secs: 0.1 }, FollowWhen::End];
    // Playlist and group both last 400 ms, the wait 400 ms.
    let cues = || {
        [
            playlist("1", &["len200.wav", "len200.wav"], 0.0, false),
            group_of("1", GroupMode::All, vec![sound("1a", "len400.wav")]),
            wait("1", 0.4),
        ]
    };
    for (point, at_ms) in points.into_iter().zip([0, 100, 400]) {
        for first in cues() {
            let mut rig = Rig::new(vec![with_follow(first, point), sound("2", "len1000.wav")]);
            let next = id_of(&rig, "2");
            rig.act(Action::Go);
            let started = |rig: &Rig| rig.runner.state(rig.now()).active.iter().any(|a| a.cue == next);
            if at_ms > 0 {
                rig.run(at_ms - 20);
                assert!(!started(&rig), "{point:?}");
            }
            rig.run(40);
            assert!(started(&rig), "{point:?}");
        }
    }
}

#[test]
fn the_playhead_skips_the_whole_chain_before_it_starts() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len200.wav"), FollowWhen::Start),
        with_follow(sound("2", "len200.wav"), FollowWhen::After { secs: 0.1 }),
        sound("3", "len200.wav"),
        sound("4", "len200.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.run(120);
    assert_eq!(sorted(rig.active()), ["1", "2", "3"]);
}

#[test]
fn a_sequence_group_chains_by_mixed_points() {
    let mut rig = Rig::new(vec![group_of(
        "1",
        GroupMode::Sequence,
        vec![
            with_follow(sound("1a", "len1000.wav"), FollowWhen::After { secs: 0.2 }),
            with_follow(sound("1b", "len300.wav"), FollowWhen::BeforeEnd { secs: 0.1 }),
            sound("1c", "len300.wav"),
        ],
    )]);
    rig.act(Action::Go);
    rig.run(190);
    assert_eq!(rig.active(), ["1a"]);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1a", "1b"]);
    rig.run(200);
    assert_eq!(sorted(rig.active()), ["1a", "1b", "1c"], "100 ms before 1b ends");
}

#[test]
fn pause_all_holds_a_chain_of_three_points() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::End),
        with_follow(sound("2", "len1000.wav"), FollowWhen::After { secs: 0.2 }),
        with_follow(sound("3", "len500.wav"), FollowWhen::BeforeEnd { secs: 0.1 }),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(400);
    assert_eq!(rig.active(), ["2"]);
    rig.act(Action::PauseAll);
    rig.run(1000);
    rig.act(Action::ResumeAll);
    rig.run(80);
    assert_eq!(rig.active(), ["2"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
    rig.act(Action::PauseAll);
    rig.run(1000);
    rig.act(Action::ResumeAll);
    rig.run(370);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["2", "3", "4"]);
}

#[test]
fn before_the_end_starts_the_next_cue_ahead_of_it() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(780);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn before_the_fade_out_starts_with_the_end_fade() {
    let song = with_sound(sound("1", "len1000.wav"), |s| (s.end_fade, s.fade_out) = (true, 0.3));
    let mut rig = Rig::new(vec![with_follow(song, FollowWhen::BeforeFadeOut), sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(680);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);

    // Without an end fade it means the end.
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len300.wav"), FollowWhen::BeforeFadeOut),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(280);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn a_playlist_starts_before_the_end_of_its_last_item_only() {
    let mut rig = Rig::new(vec![
        with_follow(
            playlist("1", &["len300.wav", "len300.wav"], 0.0, false),
            FollowWhen::BeforeEnd { secs: 0.1 },
        ),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(480);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

#[test]
fn stop_prevents_the_start_before_the_end() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(300);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(1000);
    assert!(rig.active().is_empty());
}

#[test]
fn a_wait_cue_starts_before_its_end_and_holds_while_paused() {
    let mut rig = Rig::new(vec![
        with_follow(wait("1", 0.5), FollowWhen::BeforeEnd { secs: 0.2 }),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseCue(id_of(&rig, "1")));
    rig.run(500);
    rig.act(Action::ResumeCue(id_of(&rig, "1")));
    rig.run(180);
    assert!(rig.active().is_empty());
    rig.run(40);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn a_jump_past_the_point_while_paused_starts_on_resume() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len3000.wav"), FollowWhen::BeforeEnd { secs: 0.5 }),
        sound("2", "len500.wav"),
    ]);
    rig.runner.set_settings(LocalSettings { go_lockout: 0.0, jump_end: 0.2, ..LocalSettings::default() });
    let first = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::PauseCue(first));
    rig.run(50);
    rig.act(Action::JumpEnd(first));
    rig.run(500);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::ResumeCue(first));
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
}

fn with_loop_exit(mut c: Cue, of: Option<CueId>) -> Cue {
    c.follow = Follow::new(FollowWhen::LoopExit { of });
    c
}

#[test]
fn the_loop_exit_starts_the_next_cue_when_the_vamp_is_left() {
    let song = vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    rig.run(200);
    assert_eq!(rig.active(), ["1"], "not at the exit");
    rig.run(70);
    assert_eq!(sorted(rig.active()), ["1", "3"], "at the end of the vamp's pass");
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
}

#[test]
fn the_loop_exit_without_a_running_target_goes_on_at_once() {
    let song = vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.run(10);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn the_loop_exit_waits_for_the_chosen_cue_or_the_first() {
    // Two vamps in the target group: 1a is out at 200 ms, 1b at 500 ms.
    for (of, at_ms) in [(Some("1b"), 500), (None, 200), (Some("2"), 200)] {
        let group = group_of(
            "1",
            GroupMode::All,
            vec![
                vamped("1a", "len1000.wav", &[(0.1, 0.2)], &[]),
                vamped("1b", "len1000.wav", &[(0.1, 0.5)], &[]),
            ],
        );
        let target = group.id;
        let mut rig =
            Rig::new(vec![group, exit_loop("2", target, ExitMode::LoopEnd), sound("3", "len500.wav")]);
        let exit_cue = id_of(&rig, "2");
        let of = of.map(|number| id_of(&rig, number));
        let mut show = rig.runner.show().clone();
        if let Some(c) = show.cue_mut(exit_cue) {
            c.follow = Follow::new(FollowWhen::LoopExit { of });
        }
        rig.runner.set_show(show);
        let next = id_of(&rig, "3");
        let started = |rig: &Rig| rig.runner.state(rig.now()).active.iter().any(|a| a.cue == next);
        rig.act(Action::Go);
        rig.run(150);
        rig.act(Action::Go);
        rig.run(at_ms - 170);
        assert!(!started(&rig), "{of:?}");
        rig.run(40);
        assert!(started(&rig), "{of:?}");
    }
}

#[test]
fn a_loop_exit_with_stop_ends_the_cue_there() {
    let mut song = vamped("1", "len1000.wav", &[(0.1, 0.3)], &[]);
    song.second_trigger = SecondTrigger::ExitLoop {
        exit: ExitLoop { mode: ExitMode::LoopEnd, stop: true, ..Default::default() },
    };
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::StartCue(id));
    rig.run(140);
    assert_eq!(rig.active(), ["1"]);
    rig.run(40);
    assert!(rig.active().is_empty(), "ended at the exit (300 ms) plus the stop blend");
}

#[test]
fn a_go_to_cue_only_selects_its_target() {
    let mut rig = Rig::new(vec![go_to("1", None, false), sound("2", "len300.wav"), sound("3", "len300.wav")]);
    let target = id_of(&rig, "3");
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(target), start: false });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

#[test]
fn a_go_to_cue_starts_its_target_and_skips_the_targets_chain() {
    let mut rig = Rig::new(vec![
        go_to("1", None, true),
        sound("2", "len300.wav"),
        with_follow(sound("3", "len300.wav"), FollowWhen::Start),
        sound("4", "len300.wav"),
        sound("5", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[2].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["3", "4"]);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
}

#[test]
fn a_go_to_cue_late_in_a_chain_overrides_the_playhead() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len100.wav"), FollowWhen::End),
        go_to("2", None, false),
        sound("3", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: false });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(150);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

#[test]
fn a_go_to_cue_starts_a_group_whole() {
    let group = group_of("2", GroupMode::All, vec![sound("2a", "len300.wav"), sound("2b", "len300.wav")]);
    let mut rig = Rig::new(vec![go_to("1", Some(group.id), true), group, sound("3", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(sorted(rig.active()), ["2a", "2b"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

#[test]
fn a_missing_go_to_target_is_reported_and_keeps_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(go_to("1", Some(CueId::new()), true), FollowWhen::Start),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(notices.iter().any(|n| matches!(n, Notice::TargetMissing { .. })), "{notices:?}");

    let mut rig = Rig::new(vec![go_to("1", None, true)]);
    rig.act(Action::Go);
    assert!(matches!(rig.runner.take_notices()[..], [Notice::NoTarget { .. }]));

    // A cue inside a group is there, but no valid target.
    let group = group_of("2", GroupMode::All, vec![sound("2a", "len300.wav")]);
    let inner = group_cues(&group)[0].id;
    let mut rig = Rig::new(vec![go_to("1", Some(inner), true), group]);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::TargetInGroup { target, .. } if target.number == "2a")),
        "{notices:?}"
    );
}

#[test]
fn an_exclusive_go_to_target_spares_the_cues_of_the_same_go() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len2000.wav"), FollowWhen::Start),
        go_to("2", None, true),
        sound("3", "len2000.wav"),
        sound("4", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[3].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(sorted(rig.active()), ["1", "4"]);
}

#[test]
fn a_go_to_loop_without_a_pause_is_broken_off() {
    let mut rig = Rig::new(vec![go_to("1", None, true), sound("2", "len300.wav")]);
    let mut show = rig.runner.show().clone();
    show.cues[0].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::GotoLoop { .. } | Notice::StartLoop { .. })),
        "{notices:?}"
    );
}

#[test]
fn a_go_to_loop_over_a_zero_timer_is_broken_off() {
    // The timer fires in the same tick it is set in, so the loop runs over
    // the timers, not by recursion: it must still end, and GO go on working.
    let instant_fade = fade("1", Targets::Cues(Vec::new()), VolumeAction::FadeTo, Some(0.0));
    for first in [
        with_follow(wait("1", 0.0), FollowWhen::After { secs: 0.0 }),
        with_follow(instant_fade, FollowWhen::End),
    ] {
        let mut rig = Rig::new(vec![first, go_to("2", None, true), sound("3", "len300.wav")]);
        let mut show = rig.runner.show().clone();
        show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[0].id), start: true });
        rig.runner.set_show(show);
        rig.act(Action::Go);
        rig.run(20);
        let notices = rig.runner.take_notices();
        assert!(
            notices.iter().any(|n| matches!(n, Notice::GotoLoop { .. } | Notice::StartLoop { .. })),
            "{notices:?}"
        );
        rig.run(20);
        assert!(rig.runner.take_notices().is_empty(), "the loop is over");
        rig.act(Action::SetPlayhead(rig.runner.show().cues[2].id));
        rig.act(Action::Go);
        rig.run(20);
        assert_eq!(rig.active(), ["3"]);
    }
}

fn repeat_state(rig: &Rig) -> Option<RepeatState> {
    rig.runner.state(rig.now()).repeat
}

#[test]
fn repeat_holds_the_playhead_for_its_passes() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len100.wav"), Repeat::Times(3), SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    for done in 1..3 {
        rig.act(Action::Go);
        assert_eq!(rig.playhead().as_deref(), Some("1"));
        assert_eq!(repeat_state(&rig), Some(RepeatState { done, count: Some(3) }));
        rig.run(200);
    }
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(repeat_state(&rig), None);
}

#[test]
fn repeat_forever_stays_until_the_playhead_moves_and_a_move_resets_it() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len100.wav"), Repeat::Forever, SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    for _ in 0..5 {
        rig.act(Action::Go);
        rig.run(200);
    }
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    assert_eq!(repeat_state(&rig), Some(RepeatState { done: 5, count: None }));
    rig.act(Action::PlayheadNext);
    rig.act(Action::PlayheadPrev);
    assert_eq!(repeat_state(&rig), Some(RepeatState { done: 0, count: None }));
}

#[test]
fn a_restarting_repeat_cue_counts_each_go() {
    let mut rig =
        Rig::new(vec![with_repeat(sound("1", "len500.wav"), Repeat::Times(3), SecondTrigger::Restart)]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(2));
    rig.run(450);
    assert_eq!(rig.active(), ["1"], "started anew");
}

#[test]
fn an_ignored_go_is_no_pass() {
    let mut rig = Rig::new(vec![
        with_repeat(sound("1", "len500.wav"), Repeat::Times(2), SecondTrigger::Ignore),
        sound("2", "len100.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(1));
    rig.run(500);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "after its end the GO counts");
}

#[test]
fn a_second_trigger_on_a_repeat_cue_is_no_pass() {
    let mut cue = with_repeat(sound("1", "len20000.wav"), Repeat::Times(2), SecondTrigger::FadeOut);
    if let CueKind::Sound(s) = &mut cue.kind {
        s.fade_out = 0.2;
    }
    let mut rig = Rig::new(vec![cue, sound("2", "len100.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(repeat_state(&rig).map(|r| r.done), Some(1), "the fade-out is no pass");
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(400);
    assert!(rig.active().is_empty(), "faded out");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "the second pass starts it again");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

#[test]
fn a_repeat_cue_starts_its_chain_on_every_pass() {
    let mut rig = Rig::new(vec![
        with_follow(
            with_repeat(sound("1", "len100.wav"), Repeat::Times(2), SecondTrigger::Ignore),
            FollowWhen::End,
        ),
        sound("2", "len100.wav"),
        sound("3", "len100.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(rig.active(), ["2"]);
    rig.run(100);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.run(150);
    assert_eq!(rig.active(), ["2"]);
}

fn following(rig: &Rig) -> Vec<FollowState> {
    rig.runner.state(rig.now()).following
}

#[test]
fn following_shows_a_post_wait_running_down_and_paused() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 1.0 }),
        sound("2", "len500.wav"),
    ]);
    let (first, second) = (id_of(&rig, "1"), id_of(&rig, "2"));
    rig.act(Action::Go);
    rig.run(300);
    let f = following(&rig);
    assert_eq!((f.len(), f[0].cue, f[0].after, f[0].root, f[0].paused), (1, second, first, first, false));
    assert!((f[0].remaining.unwrap() - 0.7).abs() < 0.02, "{f:?}");
    rig.act(Action::PauseCue(first));
    rig.run(500);
    let f = following(&rig);
    assert!(f[0].paused && (f[0].remaining.unwrap() - 0.7).abs() < 0.02, "{f:?}");
}

#[test]
fn following_at_the_end_shows_the_rest_of_the_cue_before() {
    let mut rig = Rig::new(vec![
        sound("0", "len3000.wav"),
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        with_follow(sound("2", "len1000.wav"), FollowWhen::End),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    rig.run(400);
    let f = following(&rig);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].cue, f[0].after, f[0].root), (id_of(&rig, "3"), id_of(&rig, "2"), id_of(&rig, "1")));
    let rest = rig.runner.state(rig.now()).active.iter().find(|a| a.cue == f[0].after).unwrap().remaining;
    assert_eq!(f[0].remaining, rest);
}

#[test]
fn following_is_unknown_at_an_open_vamp_and_empty_after_stop_all() {
    let mut rig = Rig::new(vec![
        with_follow(vamped("1", "len1000.wav", &[(0.1, 0.4)], &[]), FollowWhen::End),
        sound("2", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(following(&rig)[0].remaining, None);
    rig.act(Action::StopAll);
    assert!(following(&rig).is_empty());
}

#[test]
fn a_chain_with_the_start_is_armed_whole() {
    let cues = (1..=6)
        .map(|i| with_follow(sound(&i.to_string(), &format!("len{}.wav", 300 + i)), FollowWhen::Start));
    let mut cues: Vec<Cue> = cues.collect();
    cues[5].follow = Follow::default();
    let mut rig = Rig::new(cues);
    rig.wait_armed(id_of(&rig, "6"));
    // Each once, and in the order they start.
    let loads = rig.loader.loads.lock().unwrap().clone();
    assert_eq!(
        loads,
        (1..=6).map(|i| Path::new("media").join(format!("len{}.wav", 300 + i))).collect::<Vec<_>>()
    );
}

#[test]
fn the_cue_before_the_end_stays_armed_while_its_predecessor_runs_and_pauses() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len3000.wav"), FollowWhen::BeforeEnd { secs: 0.5 }),
        sound("2", "len311.wav"),
        sound("3", "len312.wav"),
        sound("4", "len313.wav"),
        sound("5", "len314.wav"),
    ]);
    let next = id_of(&rig, "2");
    rig.wait_armed(next);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::PauseAll);
    rig.wait_armed(id_of(&rig, "5"));
    assert!(rig.runner.is_armed(next));
    assert_eq!(loaded(&rig, "len311.wav"), 1);
}

#[test]
fn arming_follows_go_to_cues_and_stops_at_a_loop() {
    let mut rig = Rig::new(vec![
        sound("1", "len321.wav"),
        go_to("2", None, false),
        sound("3", "len323.wav"),
        sound("4", "len324.wav"),
        sound("5", "len325.wav"),
        sound("6", "len326.wav"),
        go_to("7", None, true),
    ]);
    let mut show = rig.runner.show().clone();
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[4].id), start: false });
    show.cues[6].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[4].id), start: true });
    rig.runner.set_show(show);
    rig.wait_armed(id_of(&rig, "6"));
    assert_eq!(loaded(&rig, "len323.wav"), 0, "the go-to leads past it");
    // From 5 on the walk comes back to 5 by the go-to cue 7, and ends.
    rig.act(Action::SetPlayhead(id_of(&rig, "5")));
    rig.wait_armed(id_of(&rig, "6"));
}

#[test]
fn the_cue_at_the_loop_exit_stays_armed_until_it_starts() {
    let song = vamped("1", "len3000.wav", &[(0.1, 2.0)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        with_loop_exit(exit_loop("2", id, ExitMode::LoopEnd), None),
        sound("3", "len331.wav"),
        sound("4", "len332.wav"),
        sound("5", "len333.wav"),
        sound("6", "len334.wav"),
        sound("7", "len335.wav"),
    ]);
    let next = id_of(&rig, "3");
    rig.wait_armed(next);
    rig.act(Action::Go);
    rig.run(150);
    rig.act(Action::Go);
    rig.wait_armed(id_of(&rig, "6"));
    assert!(rig.runner.is_armed(next));
    assert_eq!(loaded(&rig, "len331.wav"), 1);
}

#[test]
fn a_repeat_cue_is_not_loaded_again() {
    let mut rig =
        Rig::new(vec![with_repeat(sound("1", "len341.wav"), Repeat::Times(3), SecondTrigger::Ignore)]);
    rig.wait_armed(id_of(&rig, "1"));
    rig.act(Action::Go);
    rig.run(400);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(loaded(&rig, "len341.wav"), 1);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_pre_wait_knows_the_chain_it_belongs_to() {
    let mut next = sound("2", "len500.wav");
    next.pre_wait = 0.5;
    let mut rig = Rig::new(vec![with_follow(sound("1", "len1000.wav"), FollowWhen::Start), next]);
    rig.act(Action::Go);
    rig.run(100);
    let waiting = rig.runner.state(rig.now()).waiting;
    assert_eq!((waiting.len(), waiting[0].cue, waiting[0].root), (1, id_of(&rig, "2"), id_of(&rig, "1")));
}

#[test]
fn a_group_keeps_its_later_cues_armed_while_it_starts() {
    // The outer group starts 6.3.1 before the wait in 6.3.2 sets its timer;
    // arming in between dropped the inner group's files.
    let inner = group_of(
        "6.3.2.2",
        GroupMode::All,
        vec![sound("6.3.2.2.1", "len5000.wav"), sound("6.3.2.2.2", "len8000.wav")],
    );
    let sequence = group_of(
        "6.3.2",
        GroupMode::Sequence,
        vec![with_follow(wait("6.3.2.1", 0.5), FollowWhen::End), inner],
    );
    let outer = group_of("6.3", GroupMode::All, vec![sound("6.3.1", "len20000.wav"), sequence]);
    let id = outer.id;
    let mut rig = Rig::new(vec![outer, sound("6.4", "len300.wav")]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(sorted(rig.active()), ["6.3.1", "6.3.2.2.1", "6.3.2.2.2"]);
    let notices = rig.runner.take_notices();
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(rig.loader.loads.lock().unwrap().len(), 4, "every file loaded once");
}

#[test]
fn an_empty_playlist_goes_on_to_its_follow_cue() {
    let mut rig = Rig::new(vec![
        with_follow(playlist("1", &[], 0.0, false), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"], "{:?}", rig.runner.take_notices());
}

#[test]
fn a_playlist_arms_the_item_after_a_missing_one() {
    let list = playlist("1", &["len1000.wav", "missing.wav", "len300.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    // Time for the background loader to fail on the missing file and load the next.
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    rig.runner.take_notices();
    rig.run(600);
    assert_eq!(item(&rig), Some((2, 3)));
    let notices = rig.runner.take_notices();
    assert!(notices.iter().all(|n| !matches!(n, Notice::NotPreloaded { .. })), "{notices:?}");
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

/// The progress bar of the only cue playing, and where it says it will be in `ahead` ms.
fn bar(rig: &Rig, ahead: u64) -> (f32, f32) {
    let a = &rig.runner.state(rig.now()).active[0];
    (a.progress, a.progress + a.progress_per_sec * ahead as f32 / 1000.0)
}

/// Asserts that the bar moves on as it said, also between two position reports.
fn assert_steady(rig: &mut Rig) {
    for ms in [3, 7, 20, 40] {
        let (now, then) = bar(rig, ms);
        let later = rig.runner.state(rig.now() + Duration::from_millis(ms)).active[0].progress;
        assert!((later - then).abs() < 1e-4, "{ms} ms on: {later}, not {then}");
        assert!(later > now);
        let (_, then) = bar(rig, 50);
        rig.run(50);
        assert!((progress(rig) - then).abs() < 0.003, "{}, not {then}", progress(rig));
    }
}

#[test]
fn the_progress_moves_on_steadily_between_position_reports() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(500);
    assert!((progress(&rig) - 0.1).abs() < 0.005, "{}", progress(&rig));
    assert_steady(&mut rig);
    let id = cue_id(&rig, "1");
    rig.act(Action::PauseCue(id));
    rig.run(50);
    let (now, then) = bar(&rig, 1000);
    assert_eq!(now, then, "paused, the bar stands");
    rig.act(Action::ResumeCue(id));
    rig.run(50);
    assert_steady(&mut rig);
    // A jump shows at once, not with the next report.
    rig.act(Action::JumpForward(id));
    assert!(progress(&rig) > 0.99, "{}", progress(&rig));
}

#[test]
fn the_progress_of_a_loop_moves_on_steadily_in_each_pass() {
    let mut rig = Rig::new(vec![counted("1", 3)]);
    rig.act(Action::Go);
    rig.run(1200);
    assert!((progress(&rig) - 0.2).abs() < 0.03, "the second pass: {}", progress(&rig));
    assert_steady(&mut rig);
}

/// Reports read now and then later than others do not shake the bar (a loop's goes by the reports).
#[test]
fn positions_read_late_do_not_shake_the_progress() {
    let mut rig = Rig::new(vec![counted("1", 2)]);
    rig.act(Action::Go);
    rig.run(100);
    let mut last = progress(&rig);
    let mut out = vec![0.0; 10 * 2];
    for late in [0, 8, 0, 5, 9, 0, 7, 3, 0, 8] {
        rig.mixer.process(&mut out);
        rig.ms += 10;
        let read = rig.now() + Duration::from_millis(late);
        rig.runner.tick(read);
        let shown = rig.runner.state(rig.now() + Duration::from_millis(9)).active[0].progress;
        let step = if last < 0.105 { 0.019 } else { 0.01 };
        assert!((shown - last - step).abs() < 0.0015, "{late} ms late: {last} to {shown}");
        last = shown;
    }
}

fn paused(rig: &Rig) -> Vec<bool> {
    rig.runner.state(rig.now()).active.iter().map(|a| a.paused).collect()
}

#[test]
fn start_cue_starts_its_target_with_pre_wait_and_chain_without_the_playhead() {
    let mut first = with_follow(sound("1", "len5000.wav"), FollowWhen::Start);
    first.pre_wait = 0.1;
    let id = first.id;
    let mut rig =
        Rig::new(vec![first, sound("2", "len5000.wav"), start_cue("3", Targets::Cues(vec![id]), None)]);
    go_on(&mut rig, "3");
    assert_eq!(rig.playhead(), None, "on past the start cue, not to its target");
    rig.run(50);
    assert!(rig.active().is_empty(), "pre-wait");
    rig.run(100);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn start_cue_resumes_a_paused_target_and_leaves_a_running_one() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target, start_cue("2", Targets::Cues(vec![id]), None)]);
    rig.act(Action::Go);
    rig.run(50);
    rig.runner.take_notices();
    rig.act(Action::PauseCue(id));
    rig.run(50);
    assert_eq!(paused(&rig), [true]);
    go_on(&mut rig, "2");
    rig.run(20);
    assert_eq!(paused(&rig), [false]);
    assert_eq!(rig.runner.take_notices(), []);
    let elapsed = rig.runner.state(rig.now()).active[0].elapsed;
    go_on(&mut rig, "2");
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.active[0].elapsed > elapsed, "plays on, no restart");
    assert_eq!(rig.runner.take_notices(), [Notice::AlreadyRunning { cue: number("1") }]);
}

#[test]
fn start_cue_plays_a_sound_from_its_position() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target, start_cue("2", Targets::Cues(vec![id]), Some(2.0))]);
    go_on(&mut rig, "2");
    rig.run(50);
    assert!((progress(&rig) - 0.41).abs() < 0.02, "{}", progress(&rig));
}

/// A start cue's target started later in its file fades in there over its own fade-in time, or over the start cue's,
/// or as its file has it: from inside its fade-in at the level there, past it at full level.
#[test]
fn a_start_cue_chooses_how_its_target_fades_in_where_it_starts_it() {
    let level_after = |from: f64, fade: StartFade, fade_in: Option<f64>, ms: u64| {
        let mut target = sound("1", "len5000.wav");
        if let CueKind::Sound(s) = &mut target.kind {
            (s.fade_in, s.curves) = (2.0, FadeCurves::both(FadeCurve::LINEAR));
        }
        let mut start = start_cue("2", Targets::Cues(vec![target.id]), Some(from));
        if let CueKind::StartStop(c) = &mut start.kind {
            (c.start_fade, c.fade_in) = (fade, fade_in);
        }
        let mut rig = Rig::new(vec![target, start]);
        go_on(&mut rig, "2");
        rig.run(ms);
        10f32.powf(level_of(&rig, "1") / 20.0)
    };
    let here = level_after(1.0, StartFade::Here, None, 500);
    assert!((here - 0.25).abs() < 0.03, "a quarter into its own 2 s: {here}");
    let own = level_after(1.0, StartFade::Here, Some(1.0), 500);
    assert!((own - 0.5).abs() < 0.03, "half into the start cue's 1 s: {own}");
    let file = level_after(0.5, StartFade::File, None, 500);
    assert!((file - 0.5).abs() < 0.03, "1 s into the file's 2 s fade-in: {file}");
    let past = level_after(3.0, StartFade::File, Some(1.0), 20);
    assert!(past > 0.99, "past the file's fade-in, at once: {past}");
}

#[test]
fn a_sound_started_from_a_position_counts_its_time_left_from_there() {
    let target = with_follow(sound("1", "len5000.wav"), FollowWhen::BeforeEnd { secs: 0.5 });
    let id = target.id;
    let mut rig =
        Rig::new(vec![target, sound("2", "len5000.wav"), start_cue("3", Targets::Cues(vec![id]), Some(4.0))]);
    go_on(&mut rig, "3");
    rig.run(50);
    let state = rig.runner.state(rig.now());
    let left = state.active[0].remaining.unwrap();
    assert!((left - 0.95).abs() < 0.02, "the rest after 4 s, not the whole file: {left}");
    assert!((state.active[0].elapsed - 4.05).abs() < 0.02, "{}", state.active[0].elapsed);
    let follow = state.following[0].remaining.unwrap();
    assert!((follow - 0.45).abs() < 0.02, "{follow}");
}

#[test]
fn start_cue_on_previous_entry_and_arms_it() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        pause_cue("2", Targets::Previous(PreviousKeyword::Previous), PauseAction::Pause),
        start_cue("3", Targets::Previous(PreviousKeyword::Previous), None),
    ]);
    let id = cue_id(&rig, "1");
    rig.act(Action::SetPlayhead(cue_id(&rig, "3")));
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["1"]);
    assert!(rig.runner.take_notices().is_empty(), "armed before");
}

#[test]
fn consecutive_control_cues_target_the_previous_sound() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        pause_cue("2", Targets::Previous(PreviousKeyword::Previous), PauseAction::Pause),
        pause_cue("3", Targets::Previous(PreviousKeyword::Previous), PauseAction::Resume),
    ]);

    go_on(&mut rig, "1");
    rig.run(20);
    go_on(&mut rig, "2");
    assert!(active_state(&rig, "1").unwrap().paused);
    go_on(&mut rig, "3");
    assert!(!active_state(&rig, "1").unwrap().paused);
}

#[test]
fn stop_cue_ends_its_targets_post_wait() {
    let first = with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.3 });
    let id = first.id;
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav"), stop_cue("3", Targets::Cues(vec![id]))]);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::Go);
    rig.run(400);
    assert!(rig.active().is_empty(), "stopped, and its next cue never started");
}

#[test]
fn stop_cue_on_a_bus_stops_only_that_bus() {
    let mut other = sound("2", "len5000.wav");
    if let CueKind::Sound(s) = &mut other.kind {
        s.busses = vec![BusSend::new("b")];
    }
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len5000.wav"), FollowWhen::Start),
        other,
        stop_cue("3", Targets::Bus { bus: "main".into() }),
    ]);
    rig.add_busses(&["b"]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["2"]);
}

/// Cues share a bus if any of theirs is the same, whatever else they go to.
#[test]
fn a_cue_on_several_busses_is_reached_by_each() {
    let on = |number: &str, busses: &[&str]| {
        let busses = busses.iter().map(|bus| BusSend::new(*bus)).collect();
        with_sound(sound(number, "len5000.wav"), |s| s.busses = busses)
    };
    let rig = |last: Cue| {
        let cues = vec![on("1", &["main", "foyer"]), on("2", &["foyer", "side"]), on("3", &["side"]), last];
        let mut rig = Rig::new(cues);
        rig.add_busses(&["foyer", "side", "x"]);
        (0..3).for_each(|_| rig.act(Action::Go));
        rig.run(50);
        rig.act(Action::Go);
        rig
    };
    for (bus, left) in
        [("main", &["2", "3"][..]), ("foyer", &["3"]), ("side", &["1"]), ("x", &["1", "2", "3"])]
    {
        let mut stopped = rig(stop_cue("4", Targets::Bus { bus: bus.into() }));
        stopped.run(50);
        assert_eq!(sorted(stopped.active()), left, "{bus}");
    }

    let paused = rig(pause_cue("4", Targets::Bus { bus: "foyer".into() }, PauseAction::Pause));
    let is_paused = |number: &str| active_state(&paused, number).unwrap().paused;
    assert_eq!(["1", "2", "3"].map(is_paused), [true, true, false]);

    let on_its_busses = |action| OthersEffect { scope: OthersScope::Bus, ..effect(action, 0.05) };
    let mut faded = rig(with_others(on("4", &["x", "main"]), on_its_busses(OthersAction::FadeOut)));
    faded.run(200);
    assert_eq!(sorted(faded.active()), ["2", "3", "4"]);
    let duck = OthersEffect { duck_db: -20.0, ..on_its_busses(OthersAction::Duck) };
    let mut ducked = rig(with_others(on("4", &["side", "x"]), duck));
    ducked.run(200);
    let level = |number: &str| level_of(&ducked, number).round() as i32;
    assert_eq!(["1", "2", "3"].map(level), [0, -20, -20]);
}

/// So does a playlist in the gap between two of its items.
#[test]
fn a_playlist_in_a_gap_is_reached_by_each_of_its_busses() {
    for (bus, ends) in [("main", true), ("foyer", true), ("side", false)] {
        let mut list = playlist("1", &["len100.wav", "len2000.wav"], 0.3, false);
        *list.kind.busses_mut().unwrap() = vec![BusSend::new("main"), BusSend::new("foyer")];
        let mut rig = Rig::new(vec![list, stop_cue("2", Targets::Bus { bus: bus.into() })]);
        rig.add_busses(&["foyer", "side"]);
        rig.act(Action::Go);
        rig.run(200);
        assert!(rig.active().is_empty(), "in the gap");
        rig.act(Action::Go);
        rig.run(300);
        assert_eq!(rig.active().is_empty(), ends, "{bus}");
    }
}

#[test]
fn pause_cue_holds_a_group_and_toggle_decides_for_all_targets() {
    let a = sound("a", "len5000.wav");
    let b = sound("b", "len5000.wav");
    let (ida, idb) = (a.id, b.id);
    let group = control("1", CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![a, b] }));
    let gid = group.id;
    let mut rig = Rig::new(vec![
        group,
        pause_cue("2", Targets::Cues(vec![gid]), PauseAction::Pause),
        pause_cue("3", Targets::Cues(vec![ida, idb]), PauseAction::Toggle),
        pause_cue("4", Targets::All(AllKeyword::All), PauseAction::Resume),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [true, true]);
    rig.act(Action::ResumeCue(ida));
    rig.run(20);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [true, true], "one played, so toggle pauses both");
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(paused(&rig), [false, false]);
}

#[test]
fn pan_cue_moves_over_its_time_and_follows_at_the_end() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.2), FollowWhen::End),
        sound("3", "len5000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(100);
    let [_, r] = frame(&mut rig);
    assert!((r - 0.25).abs() < 0.02, "halfway: {r}");
    assert_eq!(rig.active(), ["1"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1", "3"]);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty());
}

#[test]
fn control_cues_without_playing_targets_end_at_once() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let reset = ResetCue { targets: Targets::Cues(vec![id]), duration: 2.0 };
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), FollowWhen::End),
        with_follow(rate_cue("3", Targets::Cues(vec![id]), Some(120.0), None, 2.0), FollowWhen::End),
        control("4", CueKind::Reset(reset)),
    ]);
    rig.act(Action::SetPlayhead(cue_id(&rig, "2")));
    rig.act(Action::Go);
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty(), "nothing plays, nothing to move");
    assert!(rig.runner.is_quiet() && !rig.runner.is_lively());
}

#[test]
fn control_cues_on_paused_targets_end_at_once() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut volume = fade("5", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(v) = &mut volume.kind {
        v.volume_db = Some(-20.0);
    }
    let reset = ResetCue { targets: Targets::Cues(vec![id]), duration: 2.0 };
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), FollowWhen::End),
        with_follow(rate_cue("3", Targets::Cues(vec![id]), Some(120.0), None, 2.0), FollowWhen::End),
        with_follow(control("4", CueKind::Reset(reset)), FollowWhen::End),
        volume,
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PauseCue(id));
    rig.act(Action::SetPlayhead(cue_id(&rig, "2")));
    rig.act(Action::Go);
    rig.run(20);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty(), "a paused voice takes the end value at once");
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn a_set_pan_stays_through_live_edits_and_the_next_playlist_item() {
    let list = playlist("1", &["len200.wav", "len2000.wav"], 0.0, false);
    let id = list.id;
    let mut rig =
        Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.0), sound("3", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((1, 2)));
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the second item keeps the pan");
    edit_sound(&mut rig, "3", |s| s.volume_db = -6.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "a live edit elsewhere leaves it");
}

#[test]
fn a_playlist_pans_every_item_and_follows_live_edits() {
    let mut list = playlist("1", &["len200.wav", "len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.pan = -1.0;
    }
    let id = list.id;
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), 1.0, 0.0)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the first item starts at the playlist's pan");
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert_eq!(frame(&mut rig), [0.5, 0.0], "and the second");
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(item(&rig), Some((2, 3)));
    assert_eq!(frame(&mut rig), [0.0, 0.5], "the third keeps the pan cue's pan");
    edit_playlist(&mut rig, "1", |p| p.volume_db = -0.0);
    edit_playlist(&mut rig, "1", |p| p.fade_out = 1.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.0, 0.5], "an edit of something else leaves it");
    edit_playlist(&mut rig, "1", |p| p.pan = 0.0);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.5], "an edited pan moves the running item");
}

#[test]
fn a_paused_pan_cue_holds_the_pan_move() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let pan = pan_cue("2", Targets::Cues(vec![id]), -1.0, 1.0);
    let pan_id = pan.id;
    let mut rig = Rig::new(vec![target, pan]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(pan_id));
    rig.run(500);
    let [l, r] = frame(&mut rig);
    assert!(l == 0.5 && (r - 0.25).abs() < 0.03, "held halfway: {r}");
    rig.act(Action::ResumeCue(pan_id));
    rig.run(600);
    assert_eq!(frame(&mut rig), [0.5, 0.0]);
}

#[test]
fn reset_cue_brings_level_and_pan_back() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut down = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![
        target,
        down,
        pan_cue("3", Targets::Cues(vec![id]), -1.0, 0.0),
        control("4", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.1 })),
    ]);
    for _ in 0..3 {
        rig.act(Action::Go);
        rig.run(100);
    }
    assert!((level_db(&rig) + 20.0).abs() < 0.1, "{}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(50);
    assert!(!rig.runner.state(rig.now()).fading.is_empty(), "shown while it moves");
    rig.run(100);
    assert!(level_db(&rig).abs() < 0.1, "{}", level_db(&rig));
    assert_eq!(frame(&mut rig), [0.5, 0.5]);
}

#[test]
fn reset_leaves_a_cue_fading_out_to_a_stop() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    rig.runner.control(Control::Reset { cue: id, fade: 0.0 }, rig.now());
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::Reset }]
    );
    rig.run(5200);
    assert!(rig.active().is_empty());
}

#[test]
fn fade_to_on_a_cue_fading_out_warns_and_leaves_it() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut up = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut up.kind {
        f.volume_db = Some(0.0);
    }
    let mut everything = fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut everything.kind {
        f.volume_db = Some(0.0);
    }
    let mut rig = Rig::new(vec![target, up, everything]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    rig.act(Action::FadeCue(id));
    rig.act(Action::Go);
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::FadeToLevel }]
    );
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [], "all running cues: no warning");
    rig.run(5200);
    assert!(rig.active().is_empty(), "the fade out went on");
}

#[test]
fn position_cue_jumps_absolute_relative_and_to_marks() {
    let song = vamped("1", "len5000.wav", &[], &[1.0, 3.0]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        position_cue("2", id, PositionTo::Absolute { secs: 2.0 }),
        position_cue("3", id, PositionTo::Relative { secs: -0.5 }),
        position_cue("4", id, PositionTo::NextMark),
        position_cue("5", id, PositionTo::PreviousMark),
        position_cue("6", id, PositionTo::Mark { index: 2 }),
        position_cue("7", id, PositionTo::Mark { index: 3 }),
        position_cue("8", id, PositionTo::Absolute { secs: 99.0 }),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.take_notices();
    // The previous mark is the one before a mark just passed.
    for (expect, number) in [(0.4, "2"), (0.3, "3"), (0.6, "4"), (0.2, "5"), (0.6, "6")] {
        go_on(&mut rig, number);
        rig.run(20);
        assert!((progress(&rig) - expect).abs() < 0.01, "cue {number}: {}", progress(&rig));
    }
    go_on(&mut rig, "7");
    rig.run(20);
    assert!((progress(&rig) - 0.6).abs() < 0.01, "no mark 3: stays");
    assert_eq!(rig.runner.take_notices(), [Notice::MarkMissing { cue: number("1") }]);
    go_on(&mut rig, "8");
    rig.run(20);
    assert!(rig.active().is_empty(), "to the end, which ends it");
}

#[test]
fn a_jump_back_before_a_vamp_left_holds_it_again() {
    let song = vamped("1", "len3000.wav", &[(0.5, 0.7)], &[]);
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        exit_loop("2", id, ExitMode::Immediate),
        position_cue("3", id, PositionTo::Absolute { secs: 0.2 }),
    ]);
    rig.act(Action::Go);
    rig.run(600);
    rig.act(Action::Go);
    rig.run(200);
    assert!(remaining(&rig).is_some(), "out of the vamp");
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!(remaining(&rig), None, "the vamp holds again");
    assert_eq!(rig.active(), ["1"]);
    // So do the rehearsal jumps.
    rig.act(Action::ExitLoopCue(id));
    rig.run(300);
    assert!(remaining(&rig).is_some());
    rig.act(Action::JumpBack(id));
    rig.run(1000);
    assert_eq!(remaining(&rig), None);
}

#[test]
fn position_cue_leaves_a_paused_cue_paused() {
    let song = sound("1", "len5000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, position_cue("2", id, PositionTo::Absolute { secs: 2.0 })]);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(id));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let state = rig.runner.state(rig.now());
    assert!(state.active[0].paused);
    assert!((state.active[0].elapsed - 2.0).abs() < 0.05, "elapsed follows: {}", state.active[0].elapsed);
}

#[test]
fn stopwatches_run_by_cue_and_command_regardless_of_stop_all() {
    let mut rig = Rig::new(vec![
        control(
            "1",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
        ),
        control(
            "2",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Stop }),
        ),
        control("3", CueKind::Stopwatch(StopwatchCue { stopwatch: None, action: StopwatchAction::Start })),
    ]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show.clone());
    let watch = |rig: &Rig| rig.runner.state(rig.now()).stopwatches[0].clone();
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false));
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::StopAll);
    rig.act(Action::PauseAll);
    rig.run(200);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (1, true), "whole seconds, rounded down");
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (1, false), "stood still");
    let now = rig.now();
    rig.runner.stopwatch("w", StopwatchAction::Start, now);
    rig.run(700);
    assert_eq!(watch(&rig).elapsed, 2, "runs on from its time (2.2 s)");
    rig.runner
        .control(Control::Stopwatch { watch: "VORSTELLUNG".into(), action: StopwatchAction::Restart }, now);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, true));
    rig.runner.stopwatch("w", StopwatchAction::Reset, now);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false));
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [Notice::NoStopwatchChosen { cue: number("3") }]);
    show.stopwatches.clear();
    rig.runner.set_show(show);
    assert!(rig.runner.state(rig.now()).stopwatches.is_empty());
}

#[test]
fn remote_volume_can_be_relative_to_the_current_level() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(20);
    let now = rig.now();
    rig.runner.control(Control::Volume { cue: id, db: -10.0, fade: 0.0, relative: false }, now);
    rig.run(50);
    rig.runner.control(Control::Volume { cue: id, db: -6.0, fade: 0.0, relative: true }, now);
    rig.run(50);
    assert!((level_db(&rig) + 16.0).abs() < 0.1, "{}", level_db(&rig));
}

/// Volume, pan and rate cues that go by a step: from where each target is, within its range, again each time.
#[test]
fn step_cues_change_by_a_step_each_time() {
    let target = sound("1", "len10000.wav");
    let hit = || Targets::Cues(vec![target.id]);
    let mut volume = fade("2", hit(), VolumeAction::FadeBy, Some(0.0));
    let mut pan = pan_cue("3", hit(), 0.25, 0.0);
    let mut rate = rate_cue("4", hit(), Some(-10.0), Some(5.0), 0.0);
    if let CueKind::Volume(c) = &mut volume.kind {
        c.volume_db = Some(-6.0);
    }
    if let CueKind::Pan(c) = &mut pan.kind {
        c.relative = true;
    }
    if let CueKind::Rate(c) = &mut rate.kind {
        c.relative = true;
    }
    let steps = [volume.id, pan.id, rate.id];
    let mut rig = Rig::new(vec![target.clone(), volume, pan, rate]);
    rig.act(Action::Go);
    rig.run(20);
    for times in 1..=3 {
        steps.iter().for_each(|id| rig.act(Action::StartCue(*id)));
        rig.run(500);
        let times = f64::from(times);
        let a = active_state(&rig, "1").unwrap();
        assert!((f64::from(a.level_db) + 6.0 * times).abs() < 0.1, "{a:?}");
        assert!((f64::from(a.pan) - 0.25 * times).abs() < 0.01, "{a:?}");
        assert!((f64::from(a.rate) - (100.0 - 10.0 * times)).abs() < 0.1, "{a:?}");
        assert!((f64::from(a.transpose) - (5.0 * times).min(12.0)).abs() < 0.01, "{a:?}");
    }
    // Fading out to a stop it is left alone.
    rig.runner.take_notices();
    rig.act(Action::FadeCue(target.id));
    rig.act(Action::StartCue(steps[0]));
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::FadeByStep }]
    );
}

#[test]
fn step_actions_move_level_pan_and_rate_by_the_settings() {
    let target = sound("1", "len10000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    let settings = LocalSettings {
        volume_step_db: 3.0,
        pan_step: 0.25,
        rate_step: 5.0,
        ..rig.runner.settings().clone()
    };
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::VolumeDown(id));
    rig.act(Action::VolumeDown(id));
    rig.act(Action::VolumeUp(id));
    rig.run(100);
    assert!((level_db(&rig) + 3.0).abs() < 0.1, "{}", level_db(&rig));
    for _ in 0..5 {
        rig.act(Action::PanRight(id));
    }
    rig.act(Action::PanLeft(id));
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.pan - 0.75).abs() < 0.01, "clamped at 1, then one step back: {a:?}");
    rig.act(Action::RateDown(id));
    rig.act(Action::RateDown(id));
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 90.0).abs() < 0.01);
}

#[test]
fn volume_steps_count_from_the_minimum_level() {
    let target = sound("1", "len10000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.runner.set_settings(LocalSettings { volume_step_db: 3.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(20);
    let volume = |rig: &mut Rig, db: f64, relative: bool| {
        let now = rig.now();
        rig.runner.control(Control::Volume { cue: id, db, fade: 0.0, relative }, now);
        rig.run(50);
        level_db(rig)
    };
    // Faded to silence: the first step up is heard, the minimum being −60 dB.
    assert!(volume(&mut rig, f64::NEG_INFINITY, false) < -100.0);
    rig.act(Action::VolumeUp(id));
    rig.run(50);
    assert!((level_db(&rig) + 57.0).abs() < 0.1, "{}", level_db(&rig));
    // Further down than the minimum: silent, and one step up is heard again.
    for _ in 0..5 {
        rig.act(Action::VolumeDown(id));
    }
    rig.run(50);
    assert!(level_db(&rig) < -100.0, "{}", level_db(&rig));
    rig.act(Action::VolumeUp(id));
    rig.run(50);
    assert!((level_db(&rig) + 57.0).abs() < 0.1, "{}", level_db(&rig));
    // The same for remote control, also in one large step.
    assert!(volume(&mut rig, -200.0, true) < -100.0);
    assert!((volume(&mut rig, 10.0, true) + 50.0).abs() < 0.1);
}

#[test]
fn restart_starts_a_running_cue_from_the_top() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::RestartCue(id));
    rig.run(50);
    assert!(rig.runner.state(rig.now()).active[0].elapsed < 0.1);
}

#[test]
fn start_cues_starting_each_other_are_broken_off() {
    let mut a = start_cue("1", Targets::Cues(vec![]), None);
    let b = start_cue("2", Targets::Cues(vec![a.id]), None);
    if let CueKind::StartStop(s) = &mut a.kind {
        s.targets = Targets::Cues(vec![b.id]);
    }
    let own = start_cue("3", Targets::Cues(vec![]), None);
    let mut own = own;
    let own_id = own.id;
    if let CueKind::StartStop(s) = &mut own.kind {
        s.targets = Targets::Cues(vec![own_id]);
    }
    let mut rig = Rig::new(vec![a, b, own]);
    rig.act(Action::Go);
    rig.run(20);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::StartLoop { .. }]), "{notices:?}");
    go_on(&mut rig, "3");
    rig.run(20);
    assert_eq!(rig.runner.take_notices(), [Notice::StartLoop { cue: number("3") }]);
}

#[test]
fn the_state_follows_the_pan_as_it_moves() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.pan = 0.3;
    }
    let id = target.id;
    let mut rig = Rig::new(vec![target, pan_cue("2", Targets::Cues(vec![id]), -1.0, 1.0)]);
    rig.act(Action::Go);
    rig.run(20);
    let pan = |rig: &Rig| rig.runner.state(rig.now()).active[0].pan;
    assert!((pan(&rig) - 0.3).abs() < 1e-6, "{}", pan(&rig));
    rig.act(Action::Go);
    rig.run(500);
    assert!((pan(&rig) + 0.35).abs() < 0.05, "halfway: {}", pan(&rig));
    rig.run(600);
    assert!((pan(&rig) + 1.0).abs() < 1e-6, "{}", pan(&rig));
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

#[test]
fn remaining_time_is_real_time_at_the_rate() {
    let mut rig = Rig::new(vec![with_speed(sound("1", "len10000.wav"), 50.0, false, 0.0)]);
    rig.act(Action::Go);
    rig.run(2000);
    let a = active_state(&rig, "1").unwrap();
    // 10 s of file at 50 % last 20 s; 2 s are gone.
    assert!((a.remaining.unwrap() - 18.0).abs() < 0.05, "{:?}", a.remaining);
    assert!((a.elapsed - 2.0).abs() < 0.02);
    assert_eq!(a.rate, 50.0);
    assert_eq!(a.transpose, 0.0);
}

#[test]
fn before_end_counts_real_time_at_the_rate() {
    let first = with_follow(
        with_speed(sound("1", "len4000.wav"), 50.0, false, 0.0),
        FollowWhen::BeforeEnd { secs: 2.0 },
    );
    let mut rig = Rig::new(vec![first, sound("2", "len200.wav")]);
    rig.act(Action::Go);
    // 4 s of file last 8 s: the next cue comes after 6 s.
    rig.run(5900);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn rate_cue_moves_the_rate_and_the_remaining_time_follows() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), Some(50.0), None, 0.0)]);
    rig.act(Action::Go);
    rig.run(1000);
    rig.act(Action::Go);
    rig.run(1000);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 50.0).abs() < 0.1, "{}", a.rate);
    // 1 s at 100 %, then 1 s at 50 %: 8.5 s of file left, 17 s at 50 %
    // (the pitch is kept: the switch to the stretcher delays the change a
    // little).
    assert!((a.remaining.unwrap() - 17.0).abs() < 0.2, "{:?}", a.remaining);
}

#[test]
fn rate_cue_with_transposition_only_keeps_the_rate() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), None, Some(3.0), 0.5)]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(1000);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.rate, 100.0);
    assert!((a.transpose - 3.0).abs() < 0.01, "{}", a.transpose);
    let notices = rig.runner.take_notices();
    assert!(!notices.iter().any(|n| matches!(n, Notice::TooManyStretchers { .. })), "{notices:?}");
}

#[test]
fn rate_cue_on_a_varispeed_cue_moves_the_pitch_along() {
    let song = with_speed(sound("1", "len10000.wav"), 100.0, false, 0.0);
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 0.2)]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01);
    // The pitch follows the rate: no transposition beyond it.
    assert_eq!(a.transpose, 0.0);
}

#[test]
fn rate_cue_follows_after_its_duration() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let cue = with_follow(rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 2.0), FollowWhen::End);
    let mut rig = Rig::new(vec![song, cue, sound("3", "len200.wav")]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(1900);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert_eq!(rig.active(), ["1", "3"]);
}

#[test]
fn a_paused_rate_cue_holds_the_rate() {
    let song = with_speed(sound("1", "len10000.wav"), 100.0, false, 0.0);
    let id = song.id;
    let rate = rate_cue("2", Targets::Cues(vec![id]), Some(50.0), None, 1.0);
    let rate_id = rate.id;
    let mut rig = Rig::new(vec![song, rate]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(rate_id));
    rig.run(1000);
    let held = active_state(&rig, "1").unwrap().rate;
    assert!((held - 75.0).abs() < 2.0, "{held}");
    assert!(!active_state(&rig, "1").unwrap().paused, "the target plays on");
    rig.act(Action::ResumeCue(rate_id));
    rig.run(1000);
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0);
}

#[test]
fn the_next_playlist_item_starts_at_the_rate_set() {
    let list = playlist("1", &["len500.wav", "len500.wav"], 0.0, false);
    let id = list.id;
    let mut rig = Rig::new(vec![list, rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 0.0)]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(700);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.item.map(|i| i.index), Some(1));
    assert!((a.rate - 80.0).abs() < 0.01, "{}", a.rate);
}

#[test]
fn reset_brings_the_rate_back() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        rate_cue("2", Targets::Cues(vec![id]), Some(70.0), Some(-2.0), 0.0),
        control("3", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.1 })),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 70.0).abs() < 0.01);
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!((a.rate, a.transpose), (100.0, 0.0));
}

#[test]
fn rate_edit_applies_to_the_running_cue_only_where_it_changed() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        sound("2", "len10000.wav"),
        rate_cue("3", Targets::Cues(vec![id]), Some(60.0), None, 0.0),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    let rate_id = rig.runner.show().cues[2].id;
    rig.act(Action::StartCue(rate_id));
    rig.run(100);
    // An edit at another cue leaves the rate cue's work alone.
    edit_sound(&mut rig, "2", |s| s.volume_db = -3.0);
    rig.run(200);
    assert!((active_state(&rig, "1").unwrap().rate - 60.0).abs() < 0.01);
    // Keeping the pitch on the cue itself keeps the rate the rate cue set.
    edit_sound(&mut rig, "1", |s| s.speed.transpose = 2.0);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 60.0).abs() < 0.01, "{}", a.rate);
    assert!((a.transpose - 2.0).abs() < 0.01, "{}", a.transpose);
    // Its own rate replaces the rate cue's.
    edit_sound(&mut rig, "1", |s| s.speed.rate = 90.0);
    rig.run(200);
    assert!((active_state(&rig, "1").unwrap().rate - 90.0).abs() < 0.01);
}

#[test]
fn too_many_stretched_cues_play_varispeed_and_warn() {
    let cues: Vec<Cue> =
        (1..=5).map(|n| with_speed(sound(&n.to_string(), "len5000.wav"), 90.0, true, 0.0)).collect();
    let mut rig = Rig::new(cues);
    for _ in 0..5 {
        rig.act(Action::Go);
    }
    rig.run(100);
    let warnings: Vec<Notice> = rig
        .runner
        .take_notices()
        .into_iter()
        .filter(|n| matches!(n, Notice::TooManyStretchers { .. }))
        .collect();
    assert_eq!(warnings, [Notice::TooManyStretchers { cue: number("5") }]);
}

#[test]
fn remote_rate_is_clamped_and_can_be_relative() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    rig.act(Action::Go);
    rig.run(100);
    let now = rig.now();
    let rate =
        |rate, relative| Control::Rate { cue: id, rate: Some(rate), transpose: None, relative, fade: 0.0 };
    rig.runner.control(rate(200.0, false), now);
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 150.0).abs() < 0.01);
    rig.runner.control(rate(90.0, false), rig.now());
    rig.runner.control(rate(-10.0, true), rig.now());
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 80.0).abs() < 0.01);
    let transpose = Control::Rate { cue: id, rate: None, transpose: Some(-5.0), relative: false, fade: 0.0 };
    rig.runner.control(transpose, rig.now());
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01 && (a.transpose + 5.0).abs() < 0.01, "{a:?}");
    // In steps, too; those beyond the range do not count on the way back.
    for step in [2.0, 20.0, -1.0] {
        let step = Control::Rate { cue: id, rate: None, transpose: Some(step), relative: true, fade: 0.0 };
        rig.runner.control(step, rig.now());
    }
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01 && (a.transpose - 11.0).abs() < 0.01, "{a:?}");
}

#[test]
fn running_roots_are_the_cues_in_no_group_that_run() {
    let mut group =
        Cue::new(CueKind::Group(GroupCue { cues: vec![sound("2.1", "len1000.wav")], ..GroupCue::default() }));
    group.number = "2".into();
    let ids = [sound("1", "len1000.wav"), group, sound("3", "len1000.wav")];
    let wanted = [ids[0].id, ids[1].id];
    let mut rig = Rig::new(ids.to_vec());
    assert!(rig.runner.running_roots().is_empty());
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.runner.running_roots(), wanted, "the group, not the cue in it");
    rig.act(Action::PauseAll);
    rig.run(100);
    assert_eq!(rig.runner.running_roots(), wanted, "paused ones too");
    rig.act(Action::StopAll);
    rig.run(100);
    assert!(rig.runner.running_roots().is_empty());
}

#[test]
fn cancel_follow_breaks_off_the_chain_and_the_cue_plays_on() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::After { secs: 0.5 }),
        with_follow(sound("2", "len1000.wav"), FollowWhen::End),
        sound("3", "len500.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::CancelFollow(id_of(&rig, "1")));
    assert!(following(&rig).is_empty());
    rig.run(600);
    assert_eq!(rig.active(), ["1"]);
    // At the end it starts nothing either.
    rig.act(Action::StartCue(id_of(&rig, "2")));
    rig.run(100);
    rig.act(Action::CancelFollow(id_of(&rig, "2")));
    rig.run(1100);
    assert!(rig.active().is_empty(), "{:?}", rig.active());
}

fn scene(title: &str) -> Cue {
    let mut c = Cue::new(CueKind::Scene(SceneCue {}));
    c.title = title.into();
    c
}

#[test]
fn the_playhead_passes_over_scene_markers() {
    let cues = vec![
        scene("Akt 1"),
        sound("1", "len200.wav"),
        scene("Akt 2"),
        scene("Szene 1"),
        sound("2", "len200.wav"),
    ];
    let (act2, last) = (cues[2].id, cues[3].id);
    let mut rig = Rig::new(cues);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "not on the first marker");
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "past both markers");
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing but a marker before it");
    rig.act(Action::PlayheadNext);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::SetPlayhead(act2));
    assert_eq!(rig.playhead().as_deref(), Some("2"), "a marker hands on to the cue after it");
    rig.runner.take_notices();
    rig.act(Action::StartCue(last));
    rig.run(20);
    assert_eq!(rig.active(), ["1"], "starting a marker does nothing");
    assert!(rig.runner.take_notices().is_empty());

    let mut rig = Rig::new(vec![sound("1", "len200.wav"), scene("Ende")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None, "a marker at the end is not stood on");
}

fn disarmed(mut c: Cue) -> Cue {
    c.disarmed = true;
    c
}

#[test]
fn the_playhead_passes_over_disarmed_cues() {
    let cues = vec![
        disarmed(sound("1", "len200.wav")),
        sound("2", "len200.wav"),
        disarmed(sound("3", "len200.wav")),
        sound("4", "len200.wav"),
        scene("II"),
        disarmed(sound("5", "len200.wav")),
        sound("6", "len200.wav"),
        sound("7", "len200.wav"),
    ];
    let ids: Vec<CueId> = cues.iter().map(|c| c.id).collect();
    let mut rig = Rig::new(cues);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::Go);
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["2".to_owned()], Some("4")));
    rig.act(Action::PlayheadPrev);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::SetPlayhead(ids[2]));
    assert_eq!(rig.playhead().as_deref(), Some("4"));
    // By scenes: to the first cue that can play, and back out of the scene again.
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("6"));
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    // Disarming the cue at the playhead passes it on; a cue that runs plays on.
    rig.runner.set_show({
        let mut show = rig.runner.show().clone();
        show.cues[1].disarmed = true;
        show
    });
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["2".to_owned()], Some("4")));
}

#[test]
fn a_disarmed_cue_started_by_hand_does_nothing() {
    let start = CueKind::StartStop(StartStopCue::new(Targets::Cues(vec![]), StartStopAction::Start));
    let out = disarmed(with_follow(sound("1", "len200.wav"), FollowWhen::Start));
    let mut starts = Cue::new(start);
    if let CueKind::StartStop(c) = &mut starts.kind {
        c.targets = Targets::Cues(vec![out.id]);
    }
    let (id, starts_id) = (out.id, starts.id);
    let mut rig = Rig::new(vec![out, sound("2", "len200.wav"), starts]);
    for action in
        [Action::StartCue(id), Action::GoCue(id), Action::StartAt(id, 50), Action::StartCue(starts_id)]
    {
        rig.act(action);
        assert!(rig.active().is_empty(), "{action:?}");
        assert_eq!(rig.runner.take_notices(), [Notice::Disarmed { cue: number("1") }], "{action:?}");
    }
    assert_eq!(rig.playhead().as_deref(), Some("2"), "where the playhead passes on to");
}

#[test]
fn a_chain_runs_on_past_a_disarmed_cue_with_its_waits() {
    let mut waits = disarmed(with_follow(sound("2", "len5000.wav"), FollowWhen::After { secs: 0.2 }));
    waits.pre_wait = 0.1;
    let cues = vec![
        with_follow(sound("1", "len1000.wav"), FollowWhen::Start),
        waits,
        with_follow(sound("3", "len1000.wav"), FollowWhen::Start),
        // Its end is now.
        disarmed(with_follow(sound("4", "len5000.wav"), FollowWhen::End)),
        sound("5", "len1000.wav"),
        with_follow(sound("6", "len1000.wav"), FollowWhen::Start),
        // A chain ends at a disarmed cue that starts nothing.
        disarmed(sound("7", "len1000.wav")),
        sound("8", "len1000.wav"),
    ];
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    assert_eq!((rig.active(), rig.playhead().as_deref()), (vec!["1".to_owned()], Some("6")));
    rig.run(290);
    assert_eq!(rig.active(), ["1"]);
    rig.run(20);
    assert_eq!(rig.active(), ["1", "3", "5"]);
    rig.act(Action::Go);
    assert_eq!((rig.active().last().map(String::as_str), rig.playhead().as_deref()), (Some("6"), Some("8")));
}

#[test]
fn disarmed_cues_are_not_loaded() {
    let cues = vec![sound("1", "len200.wav"), disarmed(sound("2", "len300.wav")), sound("3", "len400.wav")];
    let last = cues[2].id;
    let mut rig = Rig::new(cues);
    rig.wait_armed(last);
    assert!(!rig.loader.loads.lock().unwrap().iter().any(|path| path.ends_with("len300.wav")));
}

#[test]
fn the_playhead_moves_by_scenes() {
    let mut rig = Rig::new(vec![
        sound("1", "len200.wav"),
        sound("2", "len200.wav"),
        scene("Akt 2"),
        scene("Szene 1"),
        sound("3", "len200.wav"),
        sound("4", "len200.wav"),
        scene("Szene 2"),
        sound("5", "len200.wav"),
        sound("6", "len200.wav"),
    ]);
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "past both markers");
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead().as_deref(), Some("6"), "past the last scene's start: its last cue");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("5"), "to the start of its own scene");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "from a scene's start, to the one before");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "the cues before the first marker are a scene");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.act(Action::SetPlayhead(id_of(&rig, "6")));
    rig.act(Action::Go);
    assert_eq!(rig.playhead(), None);
    rig.act(Action::SceneNext);
    assert_eq!(rig.playhead(), None, "at the end it stays");
    rig.act(Action::ScenePrev);
    assert_eq!(rig.playhead().as_deref(), Some("5"));
}

#[test]
fn the_playhead_goes_to_the_first_cue_that_runs() {
    let mut rig =
        Rig::new(vec![sound("1", "len200.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    rig.act(Action::PlayheadToRunning);
    assert_eq!(rig.playhead().as_deref(), Some("1"), "nothing runs: it stays");
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PauseCue(id_of(&rig, "2")));
    assert_eq!(rig.playhead(), None);
    rig.act(Action::PlayheadToRunning);
    assert_eq!(rig.playhead().as_deref(), Some("2"), "a paused cue counts");
}

#[test]
fn go_to_a_cue_moves_the_playhead_and_goes_unless_locked_out() {
    let mut rig =
        Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav"), sound("3", "len5000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.go_lockout = 0.3;
    rig.runner.set_settings(settings);
    rig.act(Action::GoCue(id_of(&rig, "2")));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    rig.act(Action::GoCue(id_of(&rig, "1")));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("3"), "a refused GO leaves the playhead too");
    assert_eq!(rig.runner.state(rig.now()).go_rejected, 1);
}

#[test]
fn chains_run_on_past_scene_markers() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::Start),
        scene("Akt 2"),
        with_follow(sound("2", "len100.wav"), FollowWhen::End),
        scene("Szene 2"),
        sound("3", "len500.wav"),
        sound("4", "len500.wav"),
    ]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("4"), "past the whole chain");
    rig.run(20);
    assert_eq!(rig.active(), ["1", "2"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1", "3"]);
}

#[test]
fn a_go_to_on_a_scene_marker_goes_to_the_cue_after_it() {
    let act = scene("Akt 2");
    let target = act.id;
    let go_to = |start| {
        let mut c = control("1", CueKind::GoTo(GoToCue { target: Some(target), start }));
        c.title = "Gehe zu".into();
        c
    };
    let mut rig =
        Rig::new(vec![go_to(false), sound("2", "len500.wav"), act.clone(), sound("3", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.playhead().as_deref(), Some("3"));
    let mut rig = Rig::new(vec![go_to(true), sound("2", "len500.wav"), act, sound("3", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["3"]);
    assert_eq!(rig.playhead(), None);
}

#[test]
fn a_placeholder_plays_nothing_and_keeps_the_chain() {
    let mut placeholder = with_follow(sound("1", ""), FollowWhen::End);
    placeholder.title = "Gewitter".into();
    let mut rig = Rig::new(vec![placeholder, sound("2", "len500.wav")]);
    let (first, second) = (rig.runner.show().cues[0].id, rig.runner.show().cues[1].id);
    assert!(rig.runner.is_armed(first), "nothing to load");
    rig.wait_armed(second);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert_eq!(
        notices,
        [Notice::Placeholder { cue: CueName { number: "1".into(), title: "Gewitter".into() } }]
    );
    assert!(rig.loader.loads.lock().unwrap().iter().all(|p| p.ends_with("len500.wav")), "loads no file");
}

#[test]
fn a_countdown_counts_down_into_overtime() {
    let mut rig = Rig::new(vec![control(
        "1",
        CueKind::Stopwatch(StopwatchCue { stopwatch: Some("p".into()), action: StopwatchAction::Restart }),
    )]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "p".into(), name: "Pause".into(), countdown: Some(2.0) });
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show);
    let watch = |rig: &Rig, i: usize| rig.runner.state(rig.now()).stopwatches[i].clone();
    assert_eq!(watch(&rig, 0).remaining, Some(2), "stands at its start time");
    assert_eq!(watch(&rig, 1).remaining, None, "counts up");
    rig.act(Action::Go);
    assert_eq!(watch(&rig, 0).remaining, Some(2), "just started");
    rig.run(400);
    assert_eq!(watch(&rig, 0).remaining, Some(2), "whole seconds, rounded up");
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(1));
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(0), "the second it runs out");
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(-1), "runs on past 0");
    assert!(watch(&rig, 0).running);
    let now = rig.now();
    rig.runner.stopwatch("p", StopwatchAction::Reset, now);
    assert_eq!(watch(&rig, 0).remaining, Some(2));
}

fn edit_playlist(rig: &mut Rig, number: &str, f: impl FnOnce(&mut PlaylistCue)) {
    let mut cue = rig.runner.show().cues.iter().find(|c| c.number == number).unwrap().clone();
    let CueKind::Playlist(p) = &mut cue.kind else { panic!("not a playlist cue") };
    f(p);
    assert!(rig.runner.live_edit(cue));
}

#[test]
fn live_edits_of_volume_and_rate_apply_to_a_running_playlist() {
    let mut rig = Rig::new(vec![playlist("1", &["len5000.wav"], 0.0, false)]);
    rig.act(Action::Go);
    rig.run(50);
    edit_playlist(&mut rig, "1", |p| p.volume_db = -12.0);
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.speed.rate = 80.0);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01, "{}", a.rate);
}

/// `list` (a playlist) with overrides for item `index`.
fn with_overrides(mut list: Cue, index: usize, o: ItemOverrides) -> Cue {
    if let CueKind::Playlist(p) = &mut list.kind {
        p.items[index].overrides = o;
    }
    list
}

#[test]
fn an_item_gain_plays_below_the_playlist_volume_through_edits_and_fades() {
    let mut list = playlist("1", &["len200.wav", "len300.wav", "len5000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.volume_db = -3.0;
    }
    let gain = ItemOverrides { gain_db: -6.0, ..Default::default() };
    let list = with_overrides(with_overrides(list, 1, gain), 2, gain);
    let id = list.id;
    let mut down = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "the first item plays the playlist's: {}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert!((level_db(&rig) + 9.0).abs() < 0.01, "the second 6 dB below: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.volume_db = -1.0);
    rig.run(50);
    assert!((level_db(&rig) + 7.0).abs() < 0.01, "an edit keeps it below: {}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) + 16.0).abs() < 0.01, "and a fade: {}", level_db(&rig));
    rig.run(200);
    assert_eq!(item(&rig), Some((2, 3)));
    assert!((level_db(&rig) + 16.0).abs() < 0.01, "the next item starts at the fade's: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.items[2].overrides = ItemOverrides::default());
    rig.run(50);
    assert!((level_db(&rig) + 10.0).abs() < 0.01, "a removed gain applies live: {}", level_db(&rig));
}

#[test]
fn an_item_pan_replaces_the_playlists_until_a_pan_cue_moves_it() {
    let mut list = playlist("1", &["len200.wav", "len200.wav", "len2000.wav"], 0.0, false);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.pan = -1.0;
    }
    // The same file twice: only the second entry has its own pan.
    let list = with_overrides(list, 1, ItemOverrides { pan: Some(1.0), ..Default::default() });
    let id = list.id;
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), 0.0, 0.0)]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(frame(&mut rig), [0.5, 0.0], "the first item at the playlist's pan");
    rig.run(200);
    assert_eq!(item(&rig), Some((1, 3)));
    assert_eq!(frame(&mut rig), [0.0, 0.5], "the second at its own");
    edit_playlist(&mut rig, "1", |p| p.items[1].overrides.pan = Some(0.0));
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.5], "an edited override moves the running item");
    edit_playlist(&mut rig, "1", |p| p.items[1].overrides.pan = Some(1.0));
    rig.run(50);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((2, 3)));
    assert_eq!(frame(&mut rig), [0.5, 0.5], "a pan cue's pan goes on to the next item");
}

#[test]
fn steps_go_on_to_the_next_item_as_steps_and_set_values_as_values() {
    let list = playlist("1", &["len5000.wav", "len5000.wav", "len5000.wav"], 0.0, false);
    let id = list.id;
    let own = ItemOverrides { pan: Some(-1.0), rate: Some(80.0), ..Default::default() };
    let mut rig = Rig::new(vec![with_overrides(list, 1, own)]);
    rig.runner.set_settings(LocalSettings {
        pan_step: 0.5,
        rate_step: 10.0,
        ..rig.runner.settings().clone()
    });
    let settled = |rig: &mut Rig| {
        rig.run(500);
        let a = active_state(rig, "1").unwrap();
        (a.item.map(|i| i.index), a.pan, a.rate)
    };
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::PanRight(id));
    rig.act(Action::RateUp(id));
    let (index, pan, rate) = settled(&mut rig);
    assert!(index == Some(0) && (pan - 0.5).abs() < 1e-3 && (rate - 110.0).abs() < 0.01, "{pan} {rate}");
    rig.act(Action::NextItem(id));
    let (index, pan, rate) = settled(&mut rig);
    assert_eq!(index, Some(1));
    assert!((pan + 0.5).abs() < 1e-3, "that far from the item's own pan: {pan}");
    assert!((rate - 90.0).abs() < 0.01, "and from its own rate: {rate}");
    // A value sent (as a pan cue sets one) goes on as that value.
    let now = rig.now();
    rig.runner.control(Control::Pan { cue: id, pan: 0.25, fade: 0.0, relative: false }, now);
    rig.run(100);
    rig.act(Action::NextItem(id));
    let (index, pan, rate) = settled(&mut rig);
    assert_eq!(index, Some(2));
    assert!((pan - 0.25).abs() < 1e-3, "{pan}");
    assert!((rate - 110.0).abs() < 0.01, "the rate step still from the item's own: {rate}");
}

#[test]
fn reset_brings_an_item_back_to_its_own_pan() {
    let list = playlist("1", &["len5000.wav"], 0.0, false);
    let id = list.id;
    let list = with_overrides(list, 0, ItemOverrides { pan: Some(1.0), ..Default::default() });
    let mut reset = Cue::new(CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.0 }));
    reset.number = "3".into();
    let mut rig = Rig::new(vec![list, pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.0), reset]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(frame(&mut rig), [0.5, 0.0]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(frame(&mut rig), [0.0, 0.5], "back to the item's pan, not the playlist's");
}

#[test]
fn an_item_plays_at_its_own_rate_and_fade_in() {
    let list = playlist("1", &["len200.wav", "len5000.wav"], 0.0, false);
    let slow = ItemOverrides { rate: Some(50.0), ..Default::default() };
    let list = with_overrides(list, 0, slow);
    let fade_in = ItemOverrides { fade_in: Some(1.0), ..Default::default() };
    let list = with_overrides(list, 1, fade_in);
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(item(&rig), Some((0, 2)), "200 ms of file at 50 % last 400 ms");
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0);
    edit_playlist(&mut rig, "1", |p| p.speed.rate = 120.0);
    rig.run(20);
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0, "the playlist's rate does not apply to it");
    rig.run(150);
    assert_eq!(item(&rig), Some((1, 2)));
    rig.run(10);
    assert!((active_state(&rig, "1").unwrap().rate - 120.0).abs() < 0.01, "the next plays the playlist's");
    assert!(level_db(&rig) < -20.0, "fading in: {}", level_db(&rig));
}

#[test]
fn an_item_plays_from_its_own_start_to_its_own_end() {
    let list = playlist("1", &["len1000.wav", "len5000.wav"], 0.0, false);
    let list = with_overrides(list, 0, ItemOverrides { start: 0.3, end: Some(0.5), ..Default::default() });
    let list = with_overrides(list, 1, ItemOverrides { start: 4.0, ..Default::default() });
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "the first item ends after its 200 ms");
    let remaining = active_state(&rig, "1").unwrap().remaining.unwrap();
    assert!(remaining < 1.0, "the second starts at 4 s: {remaining}");
    rig.run(1000);
    assert!(active_state(&rig, "1").is_none(), "and plays to its file's end");
}

#[test]
fn a_start_past_the_end_of_the_file_fails_the_start_cue_only() {
    let target = with_sound(sound("1", "len1000.wav"), |s| s.start = 5.0);
    let start = start_cue("2", Targets::Cues(vec![target.id]), Some(0.5));
    let mut rig = Rig::new(vec![start, target]);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.active().is_empty());
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::CueFailed { cue, .. } if cue.number == "1")),
        "{notices:?}"
    );
}

#[test]
fn a_long_chain_of_instant_cues_does_not_overflow_the_stack() {
    let cues = (0..2000).map(|i| with_follow(osc_cue(&i.to_string(), None, &["/a"]), FollowWhen::Start));
    let mut rig = Rig::new(cues.chain([sound("last", "len500.wav")]).collect());
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["last"]);
}

#[test]
fn start_cues_branching_into_a_loop_are_broken_off_at_once() {
    // Four cues each starting their own group: every way through would be 4^16.
    let mut group = group_of("1", GroupMode::All, Vec::new());
    let id = group.id;
    if let CueKind::Group(g) = &mut group.kind {
        g.cues = (0..4).map(|i| start_cue(&i.to_string(), Targets::Cues(vec![id]), None)).collect();
    }
    let mut rig = Rig::new(vec![group, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [Notice::StartLoop { cue: number("0") }]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn a_group_whose_cues_are_stopped_for_another_starts_no_next_cue() {
    let stops = [
        with_others(sound("3", "len5000.wav"), effect(OthersAction::FadeOut, 0.1)),
        stop_cue("3", Targets::Bus { bus: "main".into() }),
        fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeOut, Some(0.1)),
    ];
    for stop in stops {
        let group = with_follow(
            group_of("1", GroupMode::Sequence, vec![sound("a", "len5000.wav"), sound("b", "len5000.wav")]),
            FollowWhen::End,
        );
        let mut rig = Rig::new(vec![group, sound("2", "len5000.wav"), stop]);
        rig.act(Action::Go);
        rig.run(100);
        rig.act(Action::Go);
        rig.run(300);
        assert!(!rig.active().contains(&"2".to_string()), "{:?}", rig.active());
        assert!(!rig.active().contains(&"a".to_string()));
    }
}

#[test]
fn a_group_goes_on_where_only_one_of_its_busses_is_stopped() {
    let other = with_sound(sound("b", "len400.wav"), |s| s.busses = vec![BusSend::new("b")]);
    let group =
        with_follow(group_of("1", GroupMode::All, vec![sound("a", "len5000.wav"), other]), FollowWhen::End);
    let stop = stop_cue("3", Targets::Bus { bus: "main".into() });
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav"), stop]);
    rig.add_busses(&["b"]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["b"]);
    rig.run(400);
    assert_eq!(rig.active(), ["2"], "follows the end of the rest");
}

#[test]
fn a_group_is_not_over_while_a_post_wait_in_it_runs() {
    let a = with_follow(sound("a", "len200.wav"), FollowWhen::After { secs: 0.5 });
    let group =
        with_follow(group_of("1", GroupMode::Sequence, vec![a, sound("b", "len200.wav")]), FollowWhen::End);
    let id = group.id;
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(300);
    assert!(rig.active().is_empty(), "a is over, b still to come: {:?}", rig.active());
    rig.act(Action::StartCue(id));
    rig.run(50);
    assert!(rig.active().is_empty(), "the group runs already");
    rig.run(250);
    assert_eq!(rig.active(), ["b"]);
    rig.run(200);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn deleting_a_running_group_starts_nothing() {
    let group =
        with_follow(group_of("1", GroupMode::Sequence, vec![sound("a", "len500.wav")]), FollowWhen::End);
    let mut rig = Rig::new(vec![group, sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    let mut show = rig.runner.show().clone();
    show.cues.remove(0);
    rig.runner.set_show(show);
    rig.run(20);
    assert_eq!(rig.runner.state(rig.now()).active.len(), 1, "only the cue that was running");
    rig.run(600);
    assert!(rig.active().is_empty());
}

#[test]
fn stopping_a_wait_cue_ends_it() {
    for stop in [Action::StopCue, Action::FadeCue] {
        let waiting = with_follow(wait("a", 5.0), FollowWhen::End);
        let group = group_of("1", GroupMode::Sequence, vec![waiting, sound("b", "len500.wav")]);
        for target in [group.id, group_cues(&group)[0].id] {
            let mut rig = Rig::new(vec![group.clone()]);
            rig.act(Action::Go);
            rig.run(100);
            assert_eq!(rig.runner.state(rig.now()).fading.len(), 1);
            rig.act(stop(target));
            let state = rig.runner.state(rig.now());
            assert!(state.fading.is_empty() && state.following.is_empty(), "{state:?}");
            // Started again, it runs from the top.
            rig.act(Action::StartCue(group.id));
            rig.run(100);
            assert!((rig.runner.state(rig.now()).fading[0].elapsed - 0.1).abs() < 0.02);
        }
    }
}

#[test]
fn a_cue_fading_out_for_an_exclusive_one_can_be_started_again() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_others(sound("2", "len5000.wav"), effect(OthersAction::FadeOut, 0.5)),
    ]);
    let one = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(one));
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyFading { cue: number("1") }));
    rig.act(Action::StartCue(one));
    rig.run(1000);
    assert_eq!(rig.active(), ["2", "1"]);
    assert!((elapsed(&rig, "1") - 1.0).abs() < 0.05, "from the top: {}", elapsed(&rig, "1"));
}

#[test]
fn timers_due_together_fire_in_the_order_they_were_due() {
    let after = |number: &str, secs: f64| {
        let mut c = sound(number, "len5000.wav");
        c.pre_wait = secs;
        c
    };
    let mut rig = Rig::new(vec![after("1", 0.3), after("2", 0.1), after("3", 0.2)]);
    (0..3).for_each(|_| rig.act(Action::Go));
    // The show thread stalls past all three.
    rig.ms += 500;
    rig.run(10);
    assert_eq!(rig.active(), ["2", "3", "1"]);
}

#[test]
fn a_playlist_item_without_a_free_voice_keeps_the_chain() {
    let mut show = Show::default();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "W".into(), countdown: None });
    let watch = control(
        "2",
        CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
    );
    let list = with_follow(playlist("1", &["len5000.wav", "len5000.wav"], 0.0, false), FollowWhen::End);
    show.cues = vec![sound("0", "len5000.wav"), list, watch];
    let mut rig = Rig::with_voices(Vec::new(), 1);
    rig.runner.set_show(show);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::PlayheadPrev);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(20);
    assert!(rig.runner.take_notices().contains(&Notice::TooManyVoices));
    assert_eq!(rig.active(), ["0"]);
    assert!(rig.runner.state(rig.now()).stopwatches[0].running, "the next cue started");
}

#[test]
fn a_decoder_that_panics_fails_its_file_only() {
    let mut rig = Rig::new(vec![sound("1", "panic.wav"), sound("2", "len500.wav")]);
    // The loader thread goes on with the next file.
    rig.wait_armed(id_of(&rig, "2"));
    // Loaded on the spot by the GO.
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::CueFailed { cue, .. }] if cue.number == "1"), "{notices:?}");
}

#[test]
fn stopping_the_only_running_cue_of_a_group_starts_no_next_cue() {
    type Stop = fn(CueId) -> Action;
    let stops: [Stop; 2] = [Action::StopCue, Action::FadeCue];
    for (mode, stop) in [GroupMode::All, GroupMode::Sequence].into_iter().flat_map(|m| stops.map(|s| (m, s)))
    {
        for at in [FollowWhen::End, FollowWhen::After { secs: 0.3 }] {
            let inner = with_follow(group_of("g", mode, vec![sound("a", "len5000.wav")]), FollowWhen::End);
            let outer =
                with_follow(group_of("1", GroupMode::Sequence, vec![inner, sound("b", "len5000.wav")]), at);
            let mut rig = Rig::new(vec![outer, sound("2", "len5000.wav")]);
            rig.runner.set_settings(LocalSettings { fade_all: 0.1, ..rig.runner.settings().clone() });
            rig.act(Action::Go);
            rig.run(100);
            rig.act(stop(id_of(&rig, "a")));
            assert!(rig.runner.state(rig.now()).following.is_empty());
            rig.run(500);
            assert!(rig.active().is_empty(), "{mode:?} {at:?}: {:?}", rig.active());
        }
    }
}

#[test]
fn a_stop_cue_a_gap_or_a_wait_in_a_group_ends_its_chain_too() {
    for (inside, runs) in [
        (sound("a", "len5000.wav"), 100),
        (playlist("a", &["len100.wav", "len100.wav"], 1.0, false), 300),
        (wait("a", 5.0), 100),
    ] {
        let stops = [
            stop_cue("3", Targets::Cues(vec![inside.id])),
            fade("3", Targets::Cues(vec![inside.id]), VolumeAction::FadeOut, Some(0.1)),
        ];
        for stop in stops {
            let group = group_of("1", GroupMode::All, vec![inside.clone()]);
            let mut rig =
                Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav"), stop]);
            rig.act(Action::Go);
            rig.run(runs);
            rig.act(Action::Go);
            rig.run(300);
            assert!(rig.active().is_empty(), "{:?}", rig.active());
        }
    }
}

#[test]
fn a_group_goes_on_after_a_stop_while_something_in_it_still_runs_by_itself() {
    let group = group_of("1", GroupMode::All, vec![sound("a", "len5000.wav"), sound("b", "len400.wav")]);
    let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::StopCue(id_of(&rig, "a")));
    rig.run(100);
    assert_eq!(rig.active(), ["b"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "b ended by itself");
}

#[test]
fn a_group_that_stops_its_own_cue_goes_on_as_built() {
    let music = with_follow(sound("a", "len5000.wav"), FollowWhen::After { secs: 0.1 });
    let targets = || Targets::Cues(vec![music.id]);
    for last in [stop_cue("b", targets()), fade("b", targets(), VolumeAction::FadeOut, Some(0.1))] {
        let group = group_of("1", GroupMode::Sequence, vec![music.clone(), last]);
        let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
        rig.act(Action::Go);
        rig.run(400);
        assert_eq!(rig.active(), ["2"]);
    }
}

#[test]
fn stopping_a_cue_a_fade_in_the_group_moves_ends_the_chain() {
    let a = with_follow(sound("a", "len5000.wav"), FollowWhen::Start);
    let mut down = fade("b", Targets::Cues(vec![a.id]), VolumeAction::FadeTo, Some(3.0));
    if let CueKind::Volume(v) = &mut down.kind {
        v.volume_db = Some(-20.0);
    }
    let group = group_of("1", GroupMode::Sequence, vec![a, down]);
    let mut rig = Rig::new(vec![with_follow(group, FollowWhen::End), sound("2", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::StopCue(id_of(&rig, "a")));
    rig.run(300);
    assert!(rig.active().is_empty() && rig.runner.state(rig.now()).fading.is_empty());
}

/// A sound cue "1" and `cue` aimed at it, both started; `cue` is stopped
/// after `ms` of its time.
fn stopped_after(cue: impl Fn(CueId) -> Cue, ms: u64) -> Rig {
    let target = sound("1", "len9000.wav");
    let cue = with_follow(cue(target.id), FollowWhen::End);
    let id = cue.id;
    let mut rig = Rig::new(vec![target, cue, sound("3", "len9000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(ms);
    rig.act(Action::StopCue(id));
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty() && state.following.is_empty(), "the cue is over: {state:?}");
    rig
}

#[test]
fn stopping_a_volume_cue_holds_the_level() {
    let down = |target| {
        let mut f = fade("2", Targets::Cues(vec![target]), VolumeAction::FadeTo, Some(1.0));
        if let CueKind::Volume(v) = &mut f.kind {
            (v.volume_db, v.curve) = (Some(-40.0), FadeCurve::DECIBEL);
        }
        f
    };
    let mut rig = stopped_after(down, 500);
    rig.run(20);
    let held = level_of(&rig, "1");
    assert!((held + 20.0).abs() < 0.5, "halfway: {held}");
    rig.run(2000);
    assert_eq!(rig.active(), ["1"]);
    assert!((level_of(&rig, "1") - held).abs() < 0.01);
    // A step counts from the level held.
    let step = rig.runner.settings().volume_step_db;
    rig.act(Action::VolumeUp(id_of(&rig, "1")));
    rig.run(100);
    assert!((level_of(&rig, "1") - held - step as f32).abs() < 0.05, "{}", level_of(&rig, "1"));
}

#[test]
fn stopping_a_fade_out_keeps_the_cue_running_where_it_is() {
    let out = |target| fade("2", Targets::Cues(vec![target]), VolumeAction::FadeOut, Some(0.4));
    let mut rig = stopped_after(out, 200);
    rig.run(20);
    let held = level_of(&rig, "1");
    rig.run(1000);
    assert_eq!(rig.active(), ["1"]);
    assert!((level_of(&rig, "1") - held).abs() < 0.01);
    // No longer on its way to a stop: a reset brings it back.
    rig.runner.control(Control::Reset { cue: id_of(&rig, "1"), fade: 0.0 }, rig.now());
    rig.run(100);
    assert!(level_of(&rig, "1").abs() < 0.01);
}

#[test]
fn stopping_a_pan_rate_or_reset_cue_holds_the_value() {
    let mut rig = stopped_after(|t| pan_cue("2", Targets::Cues(vec![t]), -1.0, 1.0), 500);
    rig.run(1000);
    let pan = active_state(&rig, "1").unwrap().pan;
    assert!((pan + 0.5).abs() < 0.02, "{pan}");
    rig.act(Action::PanLeft(id_of(&rig, "1")));
    rig.run(100);
    let step = rig.runner.settings().pan_step as f32;
    assert!((active_state(&rig, "1").unwrap().pan - pan + step).abs() < 0.01);

    let mut rig = stopped_after(|t| rate_cue("2", Targets::Cues(vec![t]), Some(140.0), None, 1.0), 500);
    rig.run(500);
    let state = active_state(&rig, "1").unwrap();
    assert!((state.rate - 120.0).abs() < 3.0 && state.transpose == 0.0, "{state:?}");
    rig.act(Action::RateUp(id_of(&rig, "1")));
    rig.run(100);
    let step = rig.runner.settings().rate_step as f32;
    assert!((active_state(&rig, "1").unwrap().rate - state.rate - step).abs() < 0.05);

    let reset = |t| control("2", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![t]), duration: 1.0 }));
    let target = sound("1", "len9000.wav");
    let (id, cue) = (target.id, reset(target.id));
    let reset_id = cue.id;
    let mut rig = Rig::new(vec![target, cue]);
    rig.act(Action::Go);
    rig.run(20);
    rig.runner.control(Control::Pan { cue: id, pan: 1.0, fade: 0.0, relative: false }, rig.now());
    rig.run(100);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::StopCue(reset_id));
    rig.run(1000);
    let state = active_state(&rig, "1").unwrap();
    assert!((state.pan - 0.5).abs() < 0.02 && state.level_db.abs() < 0.01, "{state:?}");
}

#[test]
fn moves_taken_over_by_newer_cues_end_and_keep_what_follows() {
    let target = sound("1", "len9000.wav");
    let hit = || Targets::Cues(vec![target.id]);
    let level = |number: &str, secs: f64| {
        let mut cue = fade(number, hit(), VolumeAction::FadeTo, Some(secs));
        if let CueKind::Volume(v) = &mut cue.kind {
            v.volume_db = Some(-20.0);
        }
        cue
    };
    let fading = |rig: &Rig| -> Vec<String> {
        let state = rig.runner.state(rig.now());
        state.fading.iter().map(|f| rig.runner.show().cue(f.cue).unwrap().number.clone()).collect()
    };
    let start = |rig: &mut Rig, number: &str| {
        rig.act(Action::StartCue(id_of(rig, number)));
        rig.run(50);
    };
    let reset = control("reset", CueKind::Reset(ResetCue { targets: hit(), duration: 0.3 }));
    let mut rig = Rig::new(vec![
        target.clone(),
        with_follow(level("down", 1.0), FollowWhen::End),
        sound("next", "len9000.wav"),
        pan_cue("pan", hit(), -1.0, 1.0),
        rate_cue("rate", hit(), Some(120.0), None, 1.0),
        level("newer", 1.0),
        reset,
    ]);
    for number in ["1", "down", "pan", "rate"] {
        start(&mut rig, number);
    }
    assert_eq!(fading(&rig), ["down", "pan", "rate"]);
    start(&mut rig, "newer");
    assert_eq!(fading(&rig), ["pan", "rate", "newer"], "only the older volume cue ends");
    start(&mut rig, "reset");
    assert_eq!(fading(&rig), ["reset"], "a reset takes over everything");
    rig.run(600);
    assert_eq!(rig.active(), ["1"], "what follows does not come early");
    assert!(level_of(&rig, "1").abs() < 0.1);
    rig.run(300);
    assert_eq!(rig.active(), ["1", "next"], "but when the fade would have ended");
}

#[test]
fn a_fade_goes_on_while_it_still_moves_something() {
    let (a, b) = (with_follow(sound("a", "len9000.wav"), FollowWhen::Start), sound("b", "len9000.wav"));
    let a_id = a.id;
    let down = fade("down", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(1.0));
    let down_id = down.id;
    let mut rig = Rig::new(vec![a, b, down]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.runner.control(Control::Reset { cue: a_id, fade: 0.1 }, rig.now());
    rig.run(50);
    assert_eq!(rig.runner.state(rig.now()).fading[0].cue, down_id, "b still fades");
}

#[test]
fn stopping_a_fade_leaves_a_newer_one_alone() {
    let target = sound("1", "len9000.wav");
    let mut down = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(2.0));
    if let CueKind::Volume(v) = &mut down.kind {
        v.volume_db = Some(-20.0);
    }
    let (id, down_id) = (target.id, down.id);
    let mut rig = Rig::new(vec![target, down]);
    rig.runner.set_settings(LocalSettings { fade_all: 0.3, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(id));
    rig.run(50);
    rig.act(Action::StopCue(down_id));
    rig.run(400);
    assert!(rig.active().is_empty(), "the fade to a stop goes on");
}

#[test]
fn a_playlist_goes_on_at_the_level_a_stopped_fade_left() {
    let list = playlist("1", &["len400.wav", "len1000.wav"], 0.0, false);
    let mut down = fade("2", Targets::Cues(vec![list.id]), VolumeAction::FadeTo, Some(0.4));
    if let CueKind::Volume(v) = &mut down.kind {
        (v.volume_db, v.curve) = (Some(-40.0), FadeCurve::DECIBEL);
    }
    let id = down.id;
    let mut rig = Rig::new(vec![list, down]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    rig.act(Action::StopCue(id));
    rig.run(50);
    let held = level_of(&rig, "1");
    rig.run(300);
    assert_eq!(item(&rig).map(|(index, _)| index), Some(1));
    assert!((level_of(&rig, "1") - held).abs() < 0.05, "{held}");
}

#[test]
fn the_waits_of_a_long_chain_do_not_drift() {
    // Waits of 15 ms, looked at every 10 ms; in groups and alone, as a
    // cue's own time and as a pre-wait.
    let mut cues = Vec::new();
    for i in 0..10 {
        cues.push(with_follow(wait(&i.to_string(), 0.015), FollowWhen::End));
        let inside = group_of("g", GroupMode::All, vec![wait("w", 0.015)]);
        cues.push(with_follow(inside, FollowWhen::End));
        let mut late = osc_cue("o", None, &["/a"]);
        late.pre_wait = 0.015;
        cues.push(with_follow(late, FollowWhen::After { secs: 0.015 }));
    }
    cues.push(sound("last", "len500.wav"));
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    // 10 · 4 · 15 ms.
    rig.run(590);
    assert!(rig.active().is_empty());
    rig.run(20);
    assert_eq!(rig.active(), ["last"]);
}

#[test]
fn after_a_long_stall_a_chain_counts_from_now() {
    let step = |number: &str| with_follow(wait(number, 0.1), FollowWhen::End);
    let mut rig = Rig::new(vec![step("1"), step("2"), step("3"), sound("4", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    rig.ms += 1000;
    rig.run(10);
    assert_eq!(rig.runner.state(rig.now()).fading[0].cue, id_of(&rig, "2"), "not all at once");
    rig.run(190);
    assert!(rig.active().is_empty());
    rig.run(20);
    assert_eq!(rig.active(), ["4"]);
}

/// Runs until the loader thread has nothing left to do (in real time).
fn wait_loaded(rig: &mut Rig) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.runner.is_lively() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
        rig.run(10);
    }
    assert!(!rig.runner.is_lively());
}

#[test]
fn a_file_known_to_fail_is_read_again_in_the_background_only() {
    let own = std::thread::current().id();
    let read_here = |rig: &Rig| rig.loader.threads.lock().unwrap().iter().filter(|t| **t == own).count();
    let loads =
        |rig: &Rig| rig.loader.loads.lock().unwrap().iter().filter(|p| p.ends_with("missing.wav")).count();
    let failed = |rig: &mut Rig| {
        let notices = rig.runner.take_notices();
        notices.iter().filter(|n| matches!(n, Notice::CueFailed { .. })).count()
    };
    // On the playhead, read ahead of its GO, and started directly, where the
    // first start has to read it on the spot.
    for armed in [true, false] {
        let mut cues: Vec<Cue> =
            (0..5).map(|i| sound(&i.to_string(), &format!("len{}.wav", 500 + i))).collect();
        cues.insert(if armed { 0 } else { 5 }, sound("broken", "missing.wav"));
        let mut rig = Rig::new(cues);
        let id = id_of(&rig, "broken");
        wait_loaded(&mut rig);
        rig.act(if armed { Action::Go } else { Action::StartCue(id) });
        let first = usize::from(!armed);
        assert_eq!((failed(&mut rig), read_here(&rig)), (1, first));
        for again in 1..4 {
            wait_loaded(&mut rig);
            let before = loads(&rig);
            rig.act(Action::StartCue(id));
            assert_eq!((failed(&mut rig), read_here(&rig)), (1, first), "told at once, {again}");
            wait_loaded(&mut rig);
            assert_eq!(loads(&rig), before + 1, "read again once, {again}");
        }
        // Repaired: read again by this start, it plays at the next.
        rig.loader.repaired.store(true, std::sync::atomic::Ordering::Relaxed);
        rig.act(Action::StartCue(id));
        wait_loaded(&mut rig);
        rig.act(Action::StartCue(id));
        rig.run(20);
        assert_eq!(rig.active(), ["broken"]);
    }
}

#[test]
fn a_repaired_file_is_armed_once_the_playhead_comes_back() {
    let cues = ["missing.wav", "len1.wav", "len2.wav", "len3.wav", "len4.wav"];
    let mut rig = Rig::new(cues.iter().enumerate().map(|(i, f)| sound(&i.to_string(), f)).collect());
    wait_loaded(&mut rig);
    rig.act(Action::PlayheadNext);
    rig.loader.repaired.store(true, std::sync::atomic::Ordering::Relaxed);
    rig.act(Action::PlayheadPrev);
    rig.wait_armed(id_of(&rig, "0"));
}

/// A list of ten cues and a board with two pages of sounds, `buttons` on each.
fn with_board(buttons: usize) -> (Rig, Vec<CueId>, Vec<CueId>) {
    let cues: Vec<Cue> = (1..=10).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    let mut rig = Rig::new(cues);
    let mut show = rig.runner.show().clone();
    for page in 0..2 {
        let mut made = BoardPage::new(format!("Page {page}"));
        for (i, cell) in made.cells().take(buttons).enumerate() {
            let mut cue = sound("", &format!("len{}.wav", 25_000 + page * 100 + i));
            cue.second_trigger = SecondTrigger::Restart;
            made.buttons.push(BoardButton::own(cell, cue));
        }
        show.soundboard.push(made);
    }
    let ids = |page: usize| show.soundboard[page].buttons.iter().filter_map(BoardButton::cue_id).collect();
    let (first, second) = (ids(0), ids(1));
    rig.runner.set_show(show);
    (rig, first, second)
}

#[test]
fn a_button_plays_beside_the_list_and_restarts() {
    let (mut rig, first, _) = with_board(2);
    rig.wait_armed(first[0]);
    rig.act(Action::Go);
    let playhead = rig.playhead();
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    assert!(rig.runner.take_notices().is_empty());
    assert_eq!(rig.playhead(), playhead);
    let running = |rig: &Rig| rig.runner.state(rig.now()).active;
    assert_eq!(running(&rig).len(), 2, "the list's cue plays on");
    rig.run(500);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    let active = running(&rig);
    assert_eq!(active.len(), 1, "no overlap: {active:?}");
    assert!(active[0].elapsed < 0.2, "from the top");
}

#[test]
fn a_board_sound_leaves_others_alone_unless_it_says_so() {
    let (mut rig, first, _) = with_board(1);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.0, ..Default::default() };
    show.cues[0] = sound("1", "len5000.wav");
    rig.runner.set_show(show.clone());
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    assert_eq!(rig.runner.state(rig.now()).active.len(), 2);
    show.cue_mut(first[0]).unwrap().others = Some(show.exclusive.effect());
    rig.runner.set_show(show);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    let active = rig.runner.state(rig.now()).active;
    assert_eq!(active.iter().map(|a| a.cue).collect::<Vec<_>>(), [first[0]]);
}

#[test]
fn a_board_sound_exclusive_on_the_board_replaces_another_and_leaves_the_list() {
    let (mut rig, first, _) = with_board(2);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len5000.wav");
    let listed = show.cues[0].id;
    let board_only = OthersEffect { scope: OthersScope::Board, ..effect(OthersAction::FadeOut, 0.0) };
    show.cue_mut(first[1]).unwrap().others = Some(board_only);
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.act(Action::StartCue(first[0]));
    rig.run(50);
    rig.act(Action::StartCue(first[1]));
    rig.run(50);
    let mut active: Vec<CueId> = rig.runner.state(rig.now()).active.iter().map(|a| a.cue).collect();
    active.sort_unstable();
    let mut expected = vec![listed, first[1]];
    expected.sort_unstable();
    assert_eq!(active, expected, "the other board sound stopped, the list's plays on");
}

#[test]
fn fading_the_board_leaves_the_list_playing() {
    let (mut rig, first, _) = with_board(2);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len9000.wav");
    let listed = show.cues[0].id;
    show.soundboard[0].buttons.push(BoardButton::link(Cell::new(4, 3), listed));
    rig.runner.set_show(show);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 0.1;
    rig.runner.set_settings(settings);
    for id in [listed, first[0], first[1]] {
        rig.act(Action::StartCue(id));
    }
    rig.run(100);
    rig.act(Action::FadeBoard);
    rig.run(300);
    let active = rig.runner.state(rig.now()).active;
    assert_eq!(active.iter().map(|a| a.cue).collect::<Vec<_>>(), [listed], "also one a button started");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn stopping_the_board_leaves_the_list_playing() {
    let (mut rig, first, second) = with_board(3);
    let mut show = rig.runner.show().clone();
    show.cues[0] = sound("1", "len9000.wav");
    let listed = show.cues[0].id;
    show.soundboard[0].buttons.push(BoardButton::link(Cell::new(4, 3), listed));
    show.cue_mut(first[2]).unwrap().pre_wait = 0.3;
    rig.runner.set_show(show);
    let mut settings = rig.runner.settings().clone();
    settings.fade_all = 5.0;
    rig.runner.set_settings(settings);
    for id in [listed, first[0], second[0]] {
        rig.act(Action::StartCue(id));
    }
    rig.run(100);
    rig.act(Action::FadeBoard);
    rig.act(Action::StartCue(first[1]));
    rig.act(Action::StartCue(first[2]));
    rig.run(100);
    let state = rig.runner.state(rig.now());
    assert_eq!((state.active.len(), state.waiting.len()), (4, 1), "fading, playing and in its pre-wait");
    rig.act(Action::StopBoard);
    rig.run(50);
    let left = |rig: &Rig| {
        let state = rig.runner.state(rig.now());
        assert!(state.waiting.is_empty());
        state.active.iter().map(|a| a.cue).collect::<Vec<_>>()
    };
    assert_eq!(left(&rig), [listed], "at once, also one a button started");
    rig.run(400);
    assert_eq!(left(&rig), [listed], "nothing follows");
    rig.act(Action::StopBoard);
    rig.run(50);
    assert_eq!(left(&rig), [listed]);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn pages_turn_up_to_the_ends_and_stay_open_over_edits() {
    let (mut rig, ..) = with_board(1);
    let pages: Vec<PageId> = rig.runner.show().soundboard.iter().map(|page| page.id).collect();
    let open = |rig: &Rig| rig.runner.state(rig.now()).page;
    assert_eq!(open(&rig), Some(pages[0]));
    rig.act(Action::PagePrev);
    assert_eq!(open(&rig), Some(pages[0]));
    rig.act(Action::PageNext);
    rig.act(Action::PageNext);
    assert_eq!(open(&rig), Some(pages[1]));
    let mut show = rig.runner.show().clone();
    show.soundboard.swap(0, 1);
    rig.runner.set_show(show.clone());
    assert_eq!(open(&rig), Some(pages[1]));
    show.soundboard.remove(0);
    rig.runner.set_show(show);
    assert_eq!(open(&rig), Some(pages[0]), "the first once it is gone");
    rig.act(Action::OpenPage(pages[1]));
    assert_eq!(open(&rig), Some(pages[0]));
}

#[test]
fn the_open_page_is_loaded_first_when_memory_is_short() {
    let (mut rig, first, second) = with_board(6);
    let mut settings = rig.runner.settings().clone();
    settings.preload_memory_mb = 2;
    rig.runner.set_settings(settings);
    rig.wait_armed(first[5]);
    assert!(!rig.runner.is_armed(second[0]), "no room");
    rig.act(Action::PageNext);
    rig.act(Action::PagePrev);
    rig.act(Action::PageNext);
    rig.run(100);
    assert!(rig.runner.is_armed(first[5]), "only once the page stays open");
    rig.run(300);
    rig.wait_armed(second[5]);
    assert!(!rig.runner.is_armed(first[5]));
}

#[test]
fn where_a_go_to_button_leads_is_loaded() {
    let mut cues: Vec<Cue> = (1..=9).map(|i| sound(&i.to_string(), "len100.wav")).collect();
    cues.push(sound("10", "len800.wav"));
    let target = cues[9].id;
    let mut rig = Rig::new(cues);
    let mut show = rig.runner.show().clone();
    let goto = Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: false }));
    let button = goto.id;
    let mut page = BoardPage::new("Page".into());
    page.buttons.push(BoardButton::own(Cell::new(0, 0), goto));
    show.soundboard.push(page);
    rig.runner.set_show(show);
    rig.wait_armed(target);
    rig.act(Action::StartCue(button));
    assert_eq!(rig.playhead().as_deref(), Some("10"));
}

#[test]
fn midi_presses_buttons_and_opens_pages() {
    let (mut rig, first, _) = with_board(1);
    let mut show = rig.runner.show().clone();
    let trigger = MidiTrigger::Note { channel: 0, note: 60 };
    let listed = show.cues[4].id;
    show.cues[4].midi_trigger = Some(trigger);
    let mut button = BoardButton::link(Cell::new(1, 0), listed);
    let ButtonContent::Link(link) = &mut button.content else { unreachable!() };
    link.midi_trigger = Some(trigger);
    show.soundboard[0].buttons.push(button);
    let own = show.cue_mut(first[0]).unwrap();
    (own.midi_trigger, own.release_trigger) = (Some(trigger), true);
    let mut fade = BoardButton::action(Cell::new(2, 0), BoardAction::FadeAll);
    let ButtonContent::Action(action) = &mut fade.content else { unreachable!() };
    action.midi_trigger = Some(trigger);
    show.soundboard[0].buttons.push(fade);
    show.soundboard[1].midi_trigger = Some(trigger);
    let page = show.soundboard[1].id;
    let actions = |pressed| midi::actions(&show, &[], midi::MidiEvent { trigger, pressed });
    assert_eq!(
        actions(true),
        [Action::FadeAll, Action::StartCue(listed), Action::StartCue(first[0]), Action::OpenPage(page)],
        "what fades out first, a cue and the button that starts it once"
    );
    assert_eq!(actions(false), [], "who pressed lets go of it");
    rig.runner.set_show(show);
}

/// The lengths of the test files `files` as the session gives them for a load at a time.
fn know_lengths(rig: &mut Rig, files: &[&str]) {
    let lengths = files
        .iter()
        .map(|f| {
            let frames: f64 = f.trim_start_matches("len").trim_end_matches(".wav").parse().unwrap();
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

/// The fade-in and end fade are part of the file: a cue started inside one is at its level there.
#[test]
fn a_start_inside_a_fade_is_at_its_level_there() {
    let mut cue = sound("1", "len3000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.fade_in, s.fade_out, s.end_fade) = (1.0, 1.0, true);
        s.curves = FadeCurves::both(FadeCurve::LINEAR);
    }
    let mut rig = Rig::new(vec![cue]);
    know_lengths(&mut rig, &["len3000.wav"]);
    load_at(&mut rig, "1", 0.5, true);
    rig.run(20);
    let a = active_state(&rig, "1").expect("playing");
    let level = 10f32.powf(a.level_db / 20.0);
    let want = a.elapsed as f32;
    assert!((level - want).abs() < 0.05, "half way into the fade-in: {level} at {}", a.elapsed);
    rig.act(Action::StopAll);
    rig.run(50);
    load_at(&mut rig, "1", 2.5, true);
    rig.run(20);
    let a = active_state(&rig, "1").expect("playing");
    let level = 10f32.powf(a.level_db / 20.0);
    let want = (3.0 - a.elapsed) as f32;
    assert!((level - want).abs() < 0.05, "half way into the end fade: {level} at {}", a.elapsed);
}

/// A load puts the cue where it would be, paused, with the playhead on it; GO plays on from there.
#[test]
fn a_load_holds_the_cue_where_it_would_be_and_go_plays_on() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    load_at(&mut rig, "1", 0.5, false);
    let a = active_state(&rig, "1").expect("loaded");
    assert!(a.paused && (a.elapsed - 0.5).abs() < 0.015, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(500);
    assert!((elapsed(&rig, "1") - 0.5).abs() < 0.015, "it waits");
    rig.act(Action::Go);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.elapsed - 0.7).abs() < 0.025, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    assert_eq!(rig.active(), ["1"], "the GO resumed the load and started nothing else");
}

/// A soundboard button that loads a start point does what the load at a time does.
#[test]
fn a_board_button_loads_its_cue_at_its_time() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    let press = Action::from(jq_show::BoardAction::load_at(id_of(&rig, "2"), 1.25, false));
    assert_eq!(press, Action::LoadAt(id_of(&rig, "2"), 1250));
    rig.act(press);
    rig.run(20);
    let a = active_state(&rig, "2").expect("loaded");
    assert!(a.paused && (a.elapsed - 1.25).abs() < 0.015, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.act(Action::Go);
    rig.run(100);
    assert!(!active_state(&rig, "2").unwrap().paused, "GO plays on");
}

/// One that starts plays from there at once, as a start at a time does.
#[test]
fn a_board_button_starts_its_cue_at_its_time() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    let press = Action::from(jq_show::BoardAction::load_at(id_of(&rig, "1"), 0.5, true));
    assert_eq!(press, Action::StartAt(id_of(&rig, "1"), 500));
    rig.act(press);
    rig.run(200);
    let a = active_state(&rig, "1").expect("started");
    assert!(!a.paused && (a.elapsed - 0.7).abs() < 0.025, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"), "the playhead moves on, as after a GO");
}

/// The time counts the chain: a cue that has ended by then has handed on to the one it continues to; GO on the
/// loaded cue plays that on.
#[test]
fn a_load_follows_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len500.wav"), FollowWhen::End),
        sound("2", "len2000.wav"),
        sound("3", "len2000.wav"),
    ]);
    know_lengths(&mut rig, &["len500.wav", "len2000.wav"]);
    load_at(&mut rig, "1", 1.2, false);
    assert_eq!(rig.active(), ["2"]);
    let a = active_state(&rig, "2").unwrap();
    assert!(a.paused && (a.elapsed - 0.7).abs() < 0.02, "{a:?}");
    rig.act(Action::Go);
    rig.run(100);
    let a = active_state(&rig, "2").unwrap();
    assert!(!a.paused && (a.elapsed - 0.8).abs() < 0.03, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("3"));
}

/// A start at a time plays at once, as a GO would.
#[test]
fn a_start_at_a_time_plays_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    load_at(&mut rig, "1", 1.0, true);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.elapsed - 1.22).abs() < 0.03, "{a:?}");
    assert_eq!(rig.playhead().as_deref(), Some("2"));
    rig.run(800);
    assert!(rig.active().is_empty(), "ends where it would");
}

/// An endless loop is where it would be by now: in its eleventh pass, where a GO 2.1 s before and a pause now leave
/// it.
#[test]
fn a_load_lands_inside_an_endless_loop() {
    let looping = || {
        let mut song = sound("1", "len200.wav");
        if let CueKind::Sound(s) = &mut song.kind {
            s.loop_mode = Repeat::Forever;
        }
        song
    };
    let mut played = Rig::new(vec![looping()]);
    played.act(Action::Go);
    played.run(2100);
    played.act(Action::PauseAll);
    played.run(20);
    let expected = active_state(&played, "1").unwrap();
    let mut rig = Rig::new(vec![looping()]);
    know_lengths(&mut rig, &["len200.wav"]);
    load_at(&mut rig, "1", 2.1, false);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.pass.map(|p| p.pass), Some(11), "{a:?}");
    assert!((a.progress - expected.progress).abs() < 0.02, "{a:?} against {expected:?}");
}

/// A running cue is not loaded; a new load replaces the one before.
#[test]
fn a_load_needs_a_cue_that_does_not_run_and_replaces_the_one_before() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    rig.act(Action::Go);
    rig.run(50);
    rig.runner.take_notices();
    load_at(&mut rig, "1", 0.5, false);
    assert!(
        rig.runner
            .take_notices()
            .iter()
            .any(|n| matches!(n, Notice::LoadRefused { why: LoadRefusal::Running, .. }))
    );
    rig.act(Action::StopAll);
    rig.run(50);
    load_at(&mut rig, "1", 0.5, false);
    load_at(&mut rig, "2", 0.3, false);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.playhead().as_deref(), Some("2"));
}

/// A playlist is on the item it would be on, the gaps counted; GO plays the rest of the list on.
#[test]
fn a_load_finds_a_playlists_item() {
    let mut rig = Rig::new(vec![playlist("P", &["len500.wav", "len500.wav", "len500.wav"], 0.2, false)]);
    know_lengths(&mut rig, &["len500.wav"]);
    // 0.5 played, 0.2 gap, then 0.3 into the second item.
    load_at(&mut rig, "P", 1.0, false);
    let a = active_state(&rig, "P").unwrap();
    assert_eq!(a.item.map(|i| i.index), Some(1), "{a:?}");
    assert!(a.paused && (a.progress - 0.6).abs() < 0.03, "{a:?}");
    rig.act(Action::Go);
    rig.run(150);
    assert_eq!(active_state(&rig, "P").unwrap().item.map(|i| i.index), Some(1));
    // Its 0.2 s left, then the gap of 0.2 s.
    rig.run(400);
    assert_eq!(active_state(&rig, "P").unwrap().item.map(|i| i.index), Some(2), "the gap, then the third");
}

/// A pan move a load lands in the middle of goes on from there once the GO plays the load on, not at once.
#[test]
fn a_load_goes_on_with_a_move_it_landed_in() {
    let target = with_follow(sound("1", "len5000.wav"), FollowWhen::Start);
    let id = target.id;
    let mut rig =
        Rig::new(vec![target, pan_cue("2", Targets::Cues(vec![id]), -1.0, 2.0), sound("3", "len5000.wav")]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!(a.paused && (a.pan + 0.5).abs() < 0.03, "halfway and held: {a:?}");
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!(!a.paused && (a.pan + 0.75).abs() < 0.03, "on from there: {a:?}");
    rig.run(600);
    assert!((active_state(&rig, "1").unwrap().pan + 1.0).abs() < 1e-3);
}

/// A cue the time would have started that runs already is not started a second time: the load is refused.
#[test]
fn a_load_that_would_start_a_running_cue_is_refused() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len2000.wav"), FollowWhen::Start), sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len2000.wav", "len5000.wav"]);
    rig.act(Action::StartCue(id_of(&rig, "2")));
    rig.run(50);
    rig.runner.take_notices();
    load_at(&mut rig, "1", 0.5, false);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(n, Notice::LoadRefused { why: LoadRefusal::Running, .. })),
        "{notices:?}"
    );
}

/// A load played on some other way (resume all) is a running cue like any other: the next load leaves it alone, and a
/// GO on it is its second trigger.
#[test]
fn a_load_resumed_otherwise_is_no_longer_held() {
    let mut c = sound("1", "len5000.wav");
    c.second_trigger = SecondTrigger::Stop;
    let mut rig = Rig::new(vec![c, sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 0.5, false);
    rig.act(Action::ResumeAll);
    rig.run(50);
    load_at(&mut rig, "2", 0.5, false);
    assert_eq!(sorted(rig.active()), ["1", "2"], "the first plays on");
    assert!(!active_state(&rig, "1").unwrap().paused);
    rig.act(Action::StartCue(id_of(&rig, "1")));
    rig.run(50);
    assert_eq!(rig.active(), ["2"], "its second trigger stopped it");
}

/// An oops after the GO that played a load on takes the load back.
#[test]
fn oops_takes_back_a_load_played_on() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), sound("2", "len5000.wav")]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.0, ..rig.runner.settings().clone() });
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1"]);
    rig.act(Action::Oops);
    rig.run(50);
    assert!(rig.active().is_empty());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
}

/// A cue with nothing to play ends at once, also in a fast-forward: what follows its end starts then.
#[test]
fn a_load_goes_on_past_a_cue_with_nothing_to_play() {
    let mut rig =
        Rig::new(vec![with_follow(sound("1", "len0.wav"), FollowWhen::End), sound("2", "len5000.wav")]);
    know_lengths(&mut rig, &["len0.wav", "len5000.wav"]);
    load_at(&mut rig, "1", 1.0, false);
    let a = active_state(&rig, "2").expect("followed");
    assert!(a.paused && (a.elapsed - 1.0).abs() < 0.015, "{a:?}");
}

/// A start at a time does to the cues that ran already what the cues on its way did, as far as it would have come:
/// an effect on the others over by now is done at once, one part-way takes the rest of its time. A load leaves them be.
#[test]
fn a_start_at_a_time_acts_on_the_cues_that_run_already() {
    let rig_with = |fade: f64| {
        let mut exclusive = sound("2", "len5000.wav");
        exclusive.others = Some(OthersEffect { effect: OthersAction::FadeOut, fade, ..Default::default() });
        let mut rig = Rig::new(vec![sound("1", "len20000.wav"), exclusive]);
        know_lengths(&mut rig, &["len20000.wav", "len5000.wav"]);
        rig.act(Action::Go);
        rig.run(50);
        rig
    };
    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 3.0, true);
    rig.run(30);
    assert_eq!(rig.active(), ["2"], "its fade over, cue 1 stopped at once");

    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 0.5, true);
    rig.run(300);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["1", "2"], "still fading");
    rig.run(300);
    assert_eq!(rig.active(), ["2"], "for the rest of the fade");

    let mut rig = rig_with(1.0);
    load_at(&mut rig, "2", 3.0, false);
    rig.run(1500);
    let a = active_state(&rig, "1").expect("a load leaves it be");
    assert!(!a.paused && a.level_db > -1.0, "{a:?}");
}

/// A volume cue on the way of a start at a time fades a cue that ran already for the rest of its time.
#[test]
fn a_start_at_a_time_goes_on_with_a_fade_of_a_cue_that_ran_already() {
    let target = sound("1", "len20000.wav");
    let f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeOut, Some(2.0));
    let mut rig = Rig::new(vec![target, f]);
    know_lengths(&mut rig, &["len20000.wav"]);
    rig.act(Action::Go);
    rig.run(50);
    load_at(&mut rig, "2", 1.0, true);
    rig.run(700);
    assert_eq!(rig.active(), ["1"], "1 s of the fade left");
    rig.run(500);
    assert!(rig.active().is_empty(), "faded out");
}

/// A cue a pause cue on the way paused stays paused after a start at a time, where it was paused.
#[test]
fn a_start_at_a_time_keeps_what_was_paused_on_the_way_paused() {
    let first = with_follow(sound("1", "len5000.wav"), FollowWhen::After { secs: 0.5 });
    let pause = pause_cue("2", Targets::Cues(vec![first.id]), PauseAction::Pause);
    let mut rig = Rig::new(vec![first, pause]);
    know_lengths(&mut rig, &["len5000.wav"]);
    load_at(&mut rig, "1", 2.0, true);
    rig.run(300);
    let a = active_state(&rig, "1").expect("held");
    assert!(a.paused && (a.elapsed - 0.5).abs() < 0.02, "{a:?}");
}

/// The stopwatch cues on the way of a load act once it plays on, as long after its GO as they were before the time
/// it was loaded at; a start at a time sets them at once.
#[test]
fn stopwatches_on_the_way_of_a_load_start_with_its_go() {
    let rig_with = || {
        let watch = control(
            "1",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
        );
        let mut rig = Rig::new(vec![with_follow(watch, FollowWhen::Start), sound("2", "len20000.wav")]);
        know_lengths(&mut rig, &["len20000.wav"]);
        let mut show = rig.runner.show().clone();
        show.stopwatches.push(Stopwatch { id: "w".into(), name: "Show".into(), countdown: None });
        rig.runner.set_show(show);
        rig
    };
    let watch = |rig: &Rig| rig.runner.state(rig.now()).stopwatches[0].clone();
    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, false);
    rig.run(1000);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false), "held with the load");
    rig.act(Action::Go);
    rig.run(600);
    assert_eq!(
        (watch(&rig).elapsed, watch(&rig).running),
        (3, true),
        "2.5 s before the load and 0.6 s since its GO"
    );

    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, true);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (2, true), "at once");

    // A stop all ends the load and what it held.
    let mut rig = rig_with();
    load_at(&mut rig, "1", 2.5, false);
    rig.act(Action::StopAll);
    rig.run(100);
    rig.act(Action::ResumeAll);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false), "a stop all ends the load");
}

/// A load far into a repeating playlist jumps over its whole passes: it lands where playing them through would, in no
/// time.
#[test]
fn a_load_far_into_a_repeating_playlist_jumps_its_passes() {
    let state_after = |files: &[&str], secs: f64, skip: bool| {
        let mut rig = Rig::new(vec![playlist("P", files, 0.5, true)]);
        know_lengths(&mut rig, &["len1000.wav"]);
        rig.runner.skip_repeats = skip;
        let took = std::time::Instant::now();
        load_at(&mut rig, "P", secs, false);
        let took = took.elapsed();
        let a = active_state(&rig, "P").expect("loaded");
        // Its rest, the gap of 0.5 s, then into the next.
        rig.act(Action::Go);
        rig.run(1200);
        let later = rig.runner.state(rig.now()).active.first().cloned();
        (a, later, took)
    };
    // Into an item: each item starts a frame (1 ms at the tests' rate) after the one before ended.
    // Passes of three items of 1 s, each with a gap of 0.5 s after it; of one item, 1.501 s.
    let three = ["len1000.wav", "len1000.wav", "len1000.wav"];
    for (files, secs) in [(&three[..], 4.503 * 300.0 + 2.0), (&three[..1], 1.501 * 900.0 + 0.5)] {
        let (through, through_later, _) = state_after(files, secs, false);
        let (jumped, jumped_later, _) = state_after(files, secs, true);
        assert_eq!(through.item, jumped.item, "{through:?} {jumped:?}");
        assert!(jumped.paused && (through.elapsed - jumped.elapsed).abs() < 0.003, "{through:?} {jumped:?}");
        let item = |state: &Option<ActiveState>| state.as_ref().and_then(|a| a.item);
        assert_eq!(item(&through_later), item(&jumped_later), "{through_later:?} {jumped_later:?}");
    }
    let (_, _, took) = state_after(&three, 86_400.0, true);
    assert!(took < Duration::from_millis(500), "a day in no time: {took:?}");
    // Shuffled anew for each pass, it jumps as well.
    let mut shuffled = playlist("P", &three, 0.5, true);
    if let CueKind::Playlist(p) = &mut shuffled.kind {
        p.shuffle = Shuffle::PerPass;
    }
    let mut rig = Rig::new(vec![shuffled]);
    know_lengths(&mut rig, &["len1000.wav"]);
    let took = std::time::Instant::now();
    load_at(&mut rig, "P", 86_400.0, false);
    assert!(took.elapsed() < Duration::from_millis(500), "{:?}", took.elapsed());
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_release_goes_by_the_cue_as_it_was_pressed() {
    let mut cue = with_second(sound("1", "len2000.wav"), SecondTrigger::Stop);
    cue.release_trigger = true;
    let id = cue.id;
    let mut rig = Rig::new(vec![cue.clone()]);
    rig.act(Action::StartCue(id));
    rig.run(50);
    // Edited while it is held: it still ends with the release.
    cue.release_trigger = false;
    rig.runner.set_show(Show { cues: vec![cue.clone()], ..Show::default() });
    rig.act(Action::ReleaseCue(id));
    rig.run(50);
    assert!(rig.active().is_empty());
    // Pressed without it, one it gets meanwhile does not count.
    rig.act(Action::StartCue(id));
    rig.run(50);
    cue.release_trigger = true;
    rig.runner.set_show(Show { cues: vec![cue], ..Show::default() });
    rig.act(Action::ReleaseCue(id));
    rig.run(50);
    assert_eq!(rig.active(), ["1"]);
}

#[test]
fn what_is_gone_is_reported() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav")]);
    rig.act(Action::StartCue(CueId::new()));
    rig.act(Action::LoadAt(CueId::new(), 0));
    rig.act(Action::OpenPage(jq_show::PageId::new()));
    let notices = rig.runner.take_notices();
    assert_eq!(notices, [Notice::CueGone, Notice::CueGone, Notice::PageGone]);
}

#[test]
fn the_playhead_and_jumps_take_the_group_of_a_cue() {
    let group = group_of("2", GroupMode::All, vec![sound("2.1", "len2000.wav"), sound("2.2", "len2000.wav")]);
    let (id, inner) = (group.id, group_cues(&group)[1].id);
    let mut rig = Rig::new(vec![sound("1", "len100.wav"), group]);
    rig.act(Action::SetPlayhead(inner));
    assert_eq!(rig.runner.playhead_cue(), Some(id), "the group it is in");
    rig.act(Action::Go);
    rig.run(1000);
    let mut settings = rig.runner.settings().clone();
    settings.jump_back = 0.5;
    rig.runner.set_settings(settings);
    let before = elapsed(&rig, "2.1");
    rig.act(Action::JumpBack(id));
    for cue in ["2.1", "2.2"] {
        assert!((before - elapsed(&rig, cue) - 0.5).abs() < 0.05, "{cue}");
    }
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

#[test]
fn a_cue_with_parts_plays_its_arrangement() {
    let first = with_follow(arranged("1", "len2000.wav", arrangement()), FollowWhen::End);
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    let a = active_state(&rig, "1").unwrap();
    let left = a.remaining.unwrap();
    assert!((left - 1.25).abs() < 0.03, "the arrangement's length: {left}");
    assert!((a.progress - 0.05 / 1.3).abs() < 0.02, "{a:?}");
    rig.run(1200);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["2"], "the next one follows the arrangement's end");

    // "Before the end" counts from the arrangement's end too.
    let first = with_follow(arranged("1", "len2000.wav", arrangement()), FollowWhen::BeforeEnd { secs: 0.3 });
    let mut rig = Rig::new(vec![first, sound("2", "len500.wav")]);
    rig.act(Action::Go);
    rig.run(950);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn start_end_vamps_and_marks_of_a_cue_with_parts_are_cue_time() {
    // Start and end in cue time: 0.2 to 1.0 of the 1.3 s.
    let mut cue = arranged("1", "len2000.wav", arrangement());
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end) = (0.2, Some(1.0));
    }
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(50);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.75).abs() < 0.03, "{left}");

    // A vamp over the repeat; a jump to a mark past it.
    let mut cue = vamped("1", "len2000.wav", &[(0.7, 1.0)], &[1.1]);
    if let CueKind::Sound(s) = &mut cue.kind {
        s.parts = arrangement();
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue, position_cue("2", id, PositionTo::Mark { index: 1 })]);
    rig.act(Action::Go);
    rig.run(2000);
    let a = active_state(&rig, "1").expect("held in the vamp");
    assert_eq!((a.remaining, a.pass.and_then(|p| p.vamp)), (None, Some(1)));
    rig.act(Action::ExitLoopCue(id));
    rig.act(Action::Go);
    rig.run(20);
    let left = remaining(&rig).unwrap();
    assert!((left - 0.18).abs() < 0.03, "from the mark at 1.1 s of 1.3 s: {left}");
}

#[test]
fn a_load_at_a_time_counts_in_the_parts() {
    let mut rig = Rig::new(vec![arranged("1", "len2000.wav", arrangement()), sound("2", "len2000.wav")]);
    know_lengths(&mut rig, &["len2000.wav"]);
    load_at(&mut rig, "1", 0.9, false);
    let a = active_state(&rig, "1").expect("loaded");
    assert!(a.paused && (a.elapsed - 0.9).abs() < 0.015, "{a:?}");
    let left = a.remaining.unwrap();
    assert!((left - 0.4).abs() < 0.02, "{left}");
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
    rig.run(150);
    assert!(rig.active().is_empty(), "over with the arrangement");
}

#[test]
fn parts_play_at_their_levels_within_the_show_maximum() {
    let parts = vec![Part::file(0.0, 1.0).gain(12.0), Part::file(1.0, 2.0).gain(-6.0)];
    let mut rig = Rig::new(vec![arranged("1", "len2000.wav", parts)]);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) - 6.0).abs() < 0.01, "capped at +6 with its loudest part: {}", level_db(&rig));
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    let loud = out[0];
    // Played at +6 dB: what the file's 0.5 gives at +6 dB.
    rig.run(1200);
    rig.mixer.process(&mut out);
    let quiet = out[0];
    let db = 20.0 * (quiet / loud).log10();
    assert!((db + 18.0).abs() < 0.01, "18 dB below the first part: {db}");
}

#[test]
fn a_draft_is_previewed_in_its_own_cue_time() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    let CueKind::Sound(mut draft) = rig.runner.show().cues[0].kind.clone() else { unreachable!() };
    draft.parts = arrangement();
    rig.runner.preview_draft(id, draft.clone(), 0.5, None);
    wait_preview_playing(&mut rig);
    rig.run(500);
    let at = preview_position(&rig);
    assert!((1.0..1.1).contains(&at), "cue time: {at}");
    rig.run(400);
    let p = rig.runner.state(rig.now()).preview;
    assert!(p.is_none(), "ends with the draft's parts: {p:?}");
    // Up to a time of the draft; the same draft moves the playing preview.
    rig.runner.preview_draft(id, draft.clone(), 0.0, Some(1.2));
    wait_preview_playing(&mut rig);
    rig.runner.preview_draft(id, draft, 0.6, Some(1.2));
    rig.run(100);
    let at = preview_position(&rig);
    assert!((0.65..0.75).contains(&at), "{at}");
    assert_eq!(rig.mixer.active_voices(), 1, "the same voice moved");
    rig.run(600);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends at 1.2 s");
    assert!(rig.runner.take_notices().is_empty());
    let sound = rig.runner.preview_sound(id).unwrap();
    assert!(sound.arranged.is_none(), "the show's cue is unchanged");
}

/// A short first part on a streamed file: the next part's start is held loaded too, and the cue is armed only
/// once both are.
#[test]
fn a_short_first_part_holds_the_next_ones_start_loaded() {
    // Chunk 1 of `stream.wav` (from 65.5 s at 1000 Hz) is not read.
    let cue = arranged("1", "stream.wav", vec![Part::file(1.0, 1.5), Part::file(70.0, 80.0)]);
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let hinted = |rig: &Rig| {
        rig.loader.streams.lock().unwrap().iter().any(|d| sorted(d.hints()) == [1000, 70_000 - 5])
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !hinted(&rig) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(hinted(&rig), "both starts held");
    assert!(!rig.runner.is_armed(id), "the second part's start is not loaded");
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    assert!(rig.runner.is_armed(id));
}

/// `list` (a playlist) with `parts` for item `index`.
fn with_item_parts(mut list: Cue, index: usize, parts: Vec<Part>) -> Cue {
    if let CueKind::Playlist(p) = &mut list.kind {
        p.items[index].parts = parts;
    }
    list
}

#[test]
fn a_playlist_item_with_parts_plays_its_arrangement() {
    // The 1.3 s arrangement of a 2 s file, from 0.2 s of it on: 1.1 s, then the next item.
    let list = with_item_parts(playlist("1", &["len2000.wav", "len500.wav"], 0.0, false), 0, arrangement());
    let list = with_overrides(list, 0, ItemOverrides { start: 0.2, ..Default::default() });
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    rig.wait_armed(id);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(item(&rig), Some((0, 2)));
    let left = remaining(&rig).unwrap();
    assert!((left - 1.05).abs() < 0.03, "the arrangement's length from its start: {left}");
    rig.run(1000);
    assert_eq!(item(&rig), Some((0, 2)));
    rig.run(100);
    assert_eq!(item(&rig), Some((1, 2)), "the next item after the arrangement's end");
}

#[test]
fn a_playlist_item_keeps_its_loudest_part_through_live_edits() {
    let parts = vec![Part::file(0.0, 1.0).gain(6.0), Part::file(1.0, 2.0).gain(-6.0)];
    let mut list = with_item_parts(playlist("1", &["len2000.wav"], 0.0, false), 0, parts);
    if let CueKind::Playlist(p) = &mut list.kind {
        p.volume_db = -12.0;
    }
    let mut rig = Rig::new(vec![list]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 6.0).abs() < 0.01, "with its loudest part: {}", level_db(&rig));
    edit_playlist(&mut rig, "1", |p| p.volume_db = -10.0);
    rig.run(50);
    assert!((level_db(&rig) + 4.0).abs() < 0.01, "an edit keeps it: {}", level_db(&rig));
}

/// As a sound cue's: a short first part of a playlist's first item holds the next part's start loaded, and the
/// playlist is armed only once both are.
#[test]
fn a_playlist_items_short_first_part_holds_the_next_ones_start_loaded() {
    let parts = vec![Part::file(1.0, 1.5), Part::file(70.0, 80.0)];
    let list = with_item_parts(playlist("1", &["stream.wav"], 0.0, false), 0, parts);
    let id = list.id;
    let mut rig = Rig::new(vec![list]);
    let hinted = |rig: &Rig| {
        rig.loader.streams.lock().unwrap().iter().any(|d| sorted(d.hints()) == [1000, 70_000 - 5])
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !hinted(&rig) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(hinted(&rig), "both starts held");
    assert!(!rig.runner.is_armed(id), "the second part's start is not loaded");
    let streams = rig.loader.streams.lock().unwrap().clone();
    for data in &streams {
        data.store(1, vec![0.5; jq_engine::stream::CHUNK_FRAMES * 2]);
    }
    assert!(rig.runner.is_armed(id));
}
