use std::sync::{Arc, Mutex, MutexGuard};

use super::processes::{Process, Processes, Session};
use super::*;
use crate::capture::tests::Bench;
use crate::capture::{CHECK_INTERVAL, CaptureStatus, Channels, RETRY_INTERVAL};

/// This program: "cue.exe", with the number 1, started by "shell.exe" (2).
const OWN: u32 = 1;

fn process(pid: u32, parent: u32, name: &str) -> Process {
    Process { pid, parent, name: name.into() }
}

/// Processes that started in the order of `started`.
fn processes(others: &[Process], started: &[u32]) -> Processes {
    let started = started.to_vec();
    let own = [process(2, 0, "shell.exe"), process(OWN, 2, "cue.exe")];
    let at = move |pid| started.iter().position(|&p| p == pid).map(|at| at as u64);
    Processes::new(own.into_iter().chain(others.iter().cloned()), at, OWN)
}

#[test]
fn a_name_means_the_topmost_process() {
    let browser = [
        process(12, 11, "browser.exe"),
        process(10, 2, "Browser.EXE"),
        process(11, 10, "helper.exe"),
        process(13, 10, "browser.exe"),
    ];
    let running = processes(&browser, &[2, 1, 10, 11, 12, 13]);
    assert_eq!(running.find("browser.exe").unwrap(), Some(10));
    assert_eq!(running.find(" BROWSER.exe ").unwrap(), Some(10));
    assert_eq!(running.find("helper.exe").unwrap(), Some(11));
    assert_eq!(running.find("browser").unwrap(), None);
    // The parent has ended.
    assert_eq!(processes(&browser[..1], &[]).find("browser.exe").unwrap(), Some(12));
}

#[test]
fn of_several_the_one_that_has_run_longest_is_meant() {
    let players = [process(20, 2, "player.exe"), process(30, 2, "player.exe"), process(40, 0, "player.exe")];
    assert_eq!(processes(&players, &[30, 40, 20]).find("player.exe").unwrap(), Some(30));
    // Where nothing is told, the lowest number; one that tells comes first.
    assert_eq!(processes(&players, &[]).find("player.exe").unwrap(), Some(20));
    assert_eq!(processes(&players, &[40]).find("player.exe").unwrap(), Some(40));
}

/// Numbers are given out again: one whose parent has ended may seem to be the child of a younger process, or of its own.
#[test]
fn a_parent_is_older_than_its_child() {
    let players = [process(20, 30, "player.exe"), process(30, 2, "player.exe")];
    assert_eq!(processes(&players, &[20, 30]).find("player.exe").unwrap(), Some(20));
    let circle = [process(20, 30, "player.exe"), process(30, 20, "player.exe")];
    assert_eq!(processes(&circle, &[30, 20]).find("player.exe").unwrap(), Some(30));
    // It ends, whatever is found.
    processes(&circle, &[]).find("player.exe").unwrap();
}

#[test]
fn this_program_is_never_captured() {
    let running = processes(&[process(20, 2, "cue.exe")], &[20, 2, 1]);
    assert!(matches!(running.find("Cue.exe"), Err(AudioError::ProgramOwn)));
    assert!(matches!(running.find("shell.exe"), Err(AudioError::ProgramParent(name)) if name == "shell.exe"));
    // Another one of that name may be.
    let running = processes(&[process(20, 0, "shell.exe")], &[20, 2, 1]);
    assert_eq!(running.find("shell.exe").unwrap(), Some(20));
}

#[test]
fn programs_are_listed_once_and_those_that_play_first() {
    let running = processes(
        &[
            process(10, 2, "browser.exe"),
            process(11, 10, "Browser.exe"),
            process(20, 2, "player.exe"),
            process(30, 2, "chat.exe"),
            process(31, 30, "msedgewebview2.exe"),
            process(32, 31, "msedgewebview2.exe"),
            process(40, 0, "msedgewebview2.exe"),
        ],
        &[],
    );
    let session = |pid, playing| Session { pid, playing, silent: false, output: 0 };
    let playing = |pid| session(pid, true);
    let idle = |pid| session(pid, false);
    let sessions = [
        idle(0),
        playing(OWN),
        idle(20),
        idle(11),
        playing(11),
        idle(10),
        // One that has ended.
        playing(99),
        playing(32),
        idle(40),
    ];
    let title = |pid| (pid == 20).then(|| "A Player".to_owned());
    let listed = running.programs(&sessions, title);
    let listed: Vec<_> = listed.iter().map(|p| (p.name.as_str(), p.title.as_str(), p.playing)).collect();
    assert_eq!(
        listed,
        [
            ("Browser.exe", "Browser.exe", true),
            ("chat.exe", "chat.exe", true),
            ("player.exe", "A Player", false),
            ("msedgewebview2.exe", "msedgewebview2.exe", false),
        ]
    );
}

/// All that the captured process has started is in the capture, so its sessions count, and no others.
#[test]
fn the_sessions_captured_are_those_of_the_process_and_what_it_has_started() {
    let running = processes(
        &[
            process(10, 2, "browser.exe"),
            process(11, 10, "helper.exe"),
            process(12, 11, "browser.exe"),
            process(20, 2, "browser.exe"),
        ],
        &[],
    );
    let session = |pid, output| Session { pid, playing: true, silent: pid == 12, output };
    let sessions = [session(2, 0), session(20, 1), session(12, 2), session(10, 3), session(99, 4)];
    let of = |pid| -> Vec<_> {
        let streams = running.streams_of(pid, &sessions);
        streams.iter().map(|stream| (stream.output.unwrap(), stream.silent)).collect()
    };
    assert_eq!(of(10), [(2, true), (3, false)]);
    assert_eq!(of(11), [(2, true)]);
    assert_eq!(of(99), [], "it has ended");
}

/// The system, as far as a source sees it.
#[derive(Default)]
struct World {
    running: Vec<Process>,
    /// How often they were listed.
    listed: usize,
    refuses: bool,
    /// The process being captured, and where its sound goes.
    captured: Option<(u32, Feed)>,
    /// Where somebody writes where else that is heard.
    found: Option<Found>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<World>>);

impl Fake {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    fn run(&self, pid: u32, name: &str) {
        self.world().running.push(process(pid, 0, name));
    }

    fn end(&self, pid: u32) {
        self.world().running.retain(|process| process.pid != pid);
    }

    fn captured(&self) -> Option<u32> {
        self.world().captured.as_ref().map(|(pid, _)| *pid)
    }

    /// Three packets, zeros or not.
    fn deliver(&self, sample: f32) {
        if let Some((_, feed)) = &mut self.world().captured {
            (0..3).for_each(|_| feed.push(&[sample; 960], 2));
        }
    }
}

struct FakeStream(Fake);

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.0.world().captured = None;
    }
}

struct FakeLookout(Fake);

impl Drop for FakeLookout {
    fn drop(&mut self) {
        self.0.world().found = None;
    }
}

impl System for Fake {
    type Process = u32;
    type Stream = FakeStream;
    type Lookout = FakeLookout;

    fn processes(&self) -> Result<Processes, AudioError> {
        let mut world = self.world();
        world.listed += 1;
        Ok(processes(&world.running, &[]))
    }

    fn hold(&self, pid: u32, _name: &str) -> Option<u32> {
        (!self.has_ended(&pid)).then_some(pid)
    }

    fn has_ended(&self, pid: &u32) -> bool {
        !self.world().running.iter().any(|process| process.pid == *pid)
    }

    fn title(&self, _process: &u32) -> Option<String> {
        Some("A Player".into())
    }

    fn capture(&self, pid: u32, sample_rate: u32, feed: Feed) -> Result<FakeStream, AudioError> {
        let mut world = self.world();
        assert_eq!(sample_rate, 48_000);
        assert!(world.captured.is_none(), "captured twice");
        if world.refuses {
            return Err(AudioError::ProgramCapture("no".into()));
        }
        world.captured = Some((pid, feed));
        Ok(FakeStream(self.clone()))
    }

    fn look_out(&self, _pid: u32, found: Found) -> FakeLookout {
        assert!(self.world().found.replace(found).is_none(), "looked for twice");
        FakeLookout(self.clone())
    }
}

fn bench(fake: &Fake) -> Bench<ProgramSource<Fake>> {
    let source = ProgramSource::new(fake.clone(), "player.exe".into(), 48_000);
    Bench::of(source, &[(1, Channels::STEREO)])
}

#[test]
fn a_program_is_captured_whether_it_plays_or_not() {
    let fake = Fake::default();
    fake.run(20, "player.exe");
    let mut bench = bench(&fake);
    assert_eq!((bench.state().status, fake.captured()), (CaptureStatus::Opening, Some(20)));
    for _ in 0..8 {
        fake.deliver(0.0);
        bench.after(CHECK_INTERVAL * 10);
    }
    let state = bench.state();
    assert_eq!((state.status, state.silent), (CaptureStatus::Running, true));
    let info = state.info.unwrap();
    assert_eq!((info.device.as_str(), info.device_detail.as_str()), ("A Player", "player.exe"));
    assert_eq!((info.sample_rate, info.channels, info.packet), (48_000, 2, 480));
    assert_eq!(bench.readers(), [(1, 480)]);
    fake.deliver(0.1);
    bench.after(CHECK_INTERVAL);
    assert!(!bench.state().silent);
    assert_eq!(fake.world().listed, 1, "only watched since");
}

#[test]
fn a_program_is_followed_over_its_end() {
    let fake = Fake::default();
    let missing =
        CaptureStatus::NotFound(jq_i18n::Detail::AudioProgramNotRunning { name: "player.exe".into() });
    let mut bench = bench(&fake);
    assert_eq!(bench.state().status, missing);
    fake.run(20, "player.exe");
    bench.after(RETRY_INTERVAL / 2);
    assert_eq!(fake.captured(), None);
    bench.after(RETRY_INTERVAL);
    fake.deliver(0.1);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.state().status, CaptureStatus::Running);
    bench.readers();
    // Another one does not matter until the first has ended.
    fake.run(10, "player.exe");
    bench.after(CHECK_INTERVAL);
    assert_eq!(fake.captured(), Some(20));
    fake.end(20);
    bench.after(CHECK_INTERVAL);
    assert_eq!(fake.captured(), Some(10), "at once");
    fake.deliver(0.1);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.readers(), [(1, 480)]);
    fake.end(10);
    bench.after(CHECK_INTERVAL);
    assert_eq!((bench.state().status, fake.captured()), (missing, None));
    let listed = fake.world().listed;
    bench.after(CHECK_INTERVAL);
    assert_eq!(fake.world().listed, listed, "looked for each second");
}

/// It is part of the capture's state, and starts from nothing with another process.
#[test]
fn where_else_a_program_is_heard_is_told_with_its_capture() {
    let fake = Fake::default();
    fake.run(20, "player.exe");
    let mut bench = bench(&fake);
    fake.deliver(0.1);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.state().direct, DirectSound::default());
    let output = ProgramOutput { name: "Speakers".into(), id: "wasapi:a".into(), is_default: false };
    let sound = DirectSound { outputs: vec![output], muted: false };
    fake.world().found.as_ref().unwrap().set(sound.clone());
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.state().direct, sound);
    fake.run(30, "player.exe");
    fake.end(20);
    bench.after(CHECK_INTERVAL);
    fake.deliver(0.1);
    bench.after(CHECK_INTERVAL);
    assert_eq!((fake.captured(), bench.state().direct), (Some(30), DirectSound::default()));
    assert!(fake.world().found.is_some());
}

#[test]
fn a_capture_that_is_refused_is_tried_again() {
    let fake = Fake::default();
    fake.run(20, "player.exe");
    fake.world().refuses = true;
    let mut bench = bench(&fake);
    let refused = CaptureStatus::Failed(jq_i18n::Detail::AudioProgramCapture { error: "no".into() });
    assert_eq!(bench.state().status, refused);
    fake.world().refuses = false;
    bench.after(RETRY_INTERVAL);
    fake.deliver(0.0);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.state().status, CaptureStatus::Running);
    // This program by its name.
    let mut own = Bench::of(ProgramSource::new(fake, "cue.exe".into(), 48_000), &[]);
    own.after(CHECK_INTERVAL);
    assert_eq!(own.state().status, CaptureStatus::Failed(jq_i18n::Detail::AudioProgramOwn));
}
