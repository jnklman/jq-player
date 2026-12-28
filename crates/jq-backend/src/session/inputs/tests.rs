//! The devices follow the runner's routes, with inputs that only exist here: no test opens a real one.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::thread::ThreadId;

use jq_audio::{AudioOutput, Sense};
use jq_core::error::AppError;
use jq_core::{Action, InputPatch, InputProblem, Notice};
use jq_engine::{InputSettings, InputWriter, input_queue};
use jq_show::{Cue, CueKind, Input, LiveCue};

use super::*;
use crate::library::Libraries;
use crate::session::tests::open_session_on;
use crate::session::{CueProblem, EditOp, Problem, Session};
use crate::testing::tempdir;
use crate::writer::Writer;

const RATE: u32 = 48_000;
/// Longer than a busy machine lets the test sleep.
const PACKET: usize = 4_800;
const PATIENCE: Duration = Duration::from_secs(10);

/// What a capture was asked for, and what it has to say.
struct World {
    spec: CaptureSpec,
    /// Those it was opened with.
    opened_with: Vec<(RouteId, Channels)>,
    routes: BTreeMap<RouteId, Channels>,
    readers: Vec<(RouteId, InputReader)>,
    writers: BTreeMap<RouteId, InputWriter>,
    /// Readers made so far.
    made: usize,
    state: CaptureState,
    /// The thread that closed it.
    closed: Option<ThreadId>,
}

impl World {
    fn is_running(&self) -> bool {
        self.state.status == CaptureStatus::Running
    }

    fn connect(&mut self, id: RouteId) {
        let (writer, reader) = input_queue(InputSettings::new(RATE, PACKET));
        self.made += 1;
        self.writers.insert(id, writer);
        self.readers.push((id, reader));
    }

    /// The device is there.
    fn run(&mut self) {
        self.state.status = CaptureStatus::Running;
        self.state.info = Some(CaptureInfo { device: "Desk".into(), channels: 2, ..CaptureInfo::default() });
        let routes: Vec<RouteId> = self.routes.keys().copied().collect();
        routes.into_iter().for_each(|id| self.connect(id));
    }

    fn fail(&mut self, status: CaptureStatus) {
        let problems = std::mem::take(&mut self.state.problems);
        self.state = CaptureState { status, problems, ..CaptureState::default() };
        self.writers.clear();
    }
}

struct FakeInput(Arc<Mutex<World>>);

impl OpenInput for FakeInput {
    fn set_route(&self, id: RouteId, channels: Channels) {
        let mut world = self.0.lock().unwrap();
        world.routes.insert(id, channels);
        if world.is_running() {
            world.connect(id);
        }
    }

    fn remove_route(&self, id: RouteId) {
        let mut world = self.0.lock().unwrap();
        world.routes.remove(&id);
        world.writers.remove(&id);
    }

    fn take_readers(&self) -> Vec<(RouteId, InputReader)> {
        std::mem::take(&mut self.0.lock().unwrap().readers)
    }

    fn state(&self) -> CaptureState {
        self.0.lock().unwrap().state.clone()
    }
}

impl Drop for FakeInput {
    fn drop(&mut self) {
        self.0.lock().unwrap().closed = Some(std::thread::current().id());
    }
}

/// Inputs that are never there unless a test says so.
#[derive(Clone, Default)]
pub(crate) struct FakeInputs(Arc<Mutex<Vec<Arc<Mutex<World>>>>>);

impl InputOpener for FakeInputs {
    fn open(&self, spec: CaptureSpec, routes: Vec<(RouteId, Channels)>) -> Box<dyn OpenInput> {
        let same = |world: &Arc<Mutex<World>>| {
            let world = world.lock().unwrap();
            world.closed.is_none() && world.spec.source == spec.source
        };
        assert!(!self.0.lock().unwrap().iter().any(same), "only once the old one is closed");
        let world = World {
            spec,
            routes: routes.iter().copied().collect(),
            opened_with: routes,
            readers: Vec::new(),
            writers: BTreeMap::new(),
            made: 0,
            state: CaptureState::default(),
            closed: None,
        };
        let world = Arc::new(Mutex::new(world));
        self.0.lock().unwrap().push(world.clone());
        Box::new(FakeInput(world))
    }

    /// The name of the thread that lists them.
    fn list(&self, host: Option<&str>) -> Result<InputDevices, Error> {
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        Ok(InputDevices { hosts: vec![thread], host: host.unwrap_or("default").into(), devices: Vec::new() })
    }

    fn programs(&self) -> Result<Option<Vec<ProgramInfo>>, Error> {
        let name = std::thread::current().name().unwrap_or_default().to_owned();
        Ok(Some(vec![ProgramInfo { title: name.clone(), name, playing: false }]))
    }
}

impl FakeInputs {
    /// Whatever is open is there, with as many channels as `samples` are for, and gets them (interleaved). Without it an
    /// input stays as it is: a device that is there never stops.
    pub(crate) fn feed(&self, samples: &[f32], channels: usize) {
        let worlds: Vec<_> = self.0.lock().unwrap().iter().map(Arc::clone).collect();
        for world in worlds {
            let mut world = world.lock().unwrap();
            if world.closed.is_some() {
                continue;
            }
            if !world.is_running() {
                world.run();
            }
            let world = &mut *world;
            if samples.iter().any(|sample| *sample != 0.0) {
                world.state.sound = Some(Instant::now());
            }
            for (id, writer) in &mut world.writers {
                let Channels { left, right } = world.routes[id];
                let pick = |frame: &[f32], of: u16| frame.get(usize::from(of) - 1).copied().unwrap_or(0.0);
                let frames = samples.chunks_exact(channels);
                writer.push_frames(frames.map(|frame| [pick(frame, left), pick(frame, right)]));
            }
        }
    }

    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// The capture opened as the `index`th.
    fn capture(&self, index: usize) -> Arc<Mutex<World>> {
        self.0.lock().unwrap()[index].clone()
    }

    /// Those that are open.
    fn open(&self) -> usize {
        self.0.lock().unwrap().iter().filter(|world| world.lock().unwrap().closed.is_none()).count()
    }

    #[track_caller]
    fn wait_for_open(&self, count: usize) {
        let start = Instant::now();
        while self.open() != count {
            assert!(start.elapsed() < PATIENCE, "{} are open", self.open());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Until the source opened at `index` is closed, whether or not another is open by then.
    fn wait_for_closed(&self, index: usize) {
        let start = Instant::now();
        while self.capture(index).lock().unwrap().closed.is_none() {
            assert!(start.elapsed() < PATIENCE, "{index} is open");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn device(name: &str, channels: &[u16]) -> InputPatch {
    InputPatch::new(InputSource::Device {
        host: None,
        device: Some(name.into()),
        channels: channels.to_vec(),
    })
}

/// A session without a real output, and a clock that only the test moves.
struct Rig {
    /// `None` once it is closed.
    session: Option<Session>,
    inputs: FakeInputs,
    writer: Writer,
    dir: PathBuf,
    now: Instant,
    notices: Vec<Notice>,
}

impl std::ops::Deref for Rig {
    type Target = Session;
    fn deref(&self) -> &Session {
        self.session.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Rig {
    fn deref_mut(&mut self) -> &mut Session {
        self.session.as_mut().unwrap()
    }
}

fn open(dir: &Path, writer: &Writer, inputs: &FakeInputs) -> Session {
    let settings = LocalSettings { device: Some("no such output".into()), ..LocalSettings::default() };
    settings.save(&dir.join("settings.json"), "none").unwrap();
    let opener = Arc::new(inputs.clone());
    let mut session = open_session_on(dir, writer, Libraries::bundled(), opener, &mut Vec::new());
    assert!(session.audio_error.take().is_some(), "a real output is open");
    session
}

impl Rig {
    /// The inputs "mic" and "line" are on channels 1 and 2 of the same device; `used` have a cue each.
    fn new(name: &str, used: &[&str]) -> Self {
        let dir = tempdir(name);
        let (writer, _) = Writer::spawn();
        let inputs = FakeInputs::default();
        let session = open(&dir, &writer, &inputs);
        let now = Instant::now();
        let mut rig = Self { session: Some(session), inputs, writer, dir, now, notices: Vec::new() };
        rig.patch([("mic".to_owned(), device("desk", &[1])), ("line".to_owned(), device("desk", &[2]))]);
        let inputs = vec![Input::new("mic", "Lectern"), Input::new("line", "Player")];
        rig.edit(EditOp::SetInputs { inputs }, &mut Vec::new()).unwrap();
        rig.use_inputs(used);
        rig
    }

    fn patch(&mut self, inputs: impl Into<InputPatches>) {
        let settings = LocalSettings { input_routing: inputs.into(), ..self.settings.clone() };
        self.set_settings(settings, &mut Vec::new()).unwrap();
    }

    /// The show's cues are one of each of these inputs.
    fn use_inputs(&mut self, used: &[&str]) {
        let cues = used.iter().map(|&input| Cue::new(CueKind::Live(LiveCue::new(input)))).collect();
        self.editor.change(|show| show.cues = cues);
        self.show_changed();
    }

    /// A tick `ms` later; whether the view changed.
    fn tick(&mut self, ms: u64) -> bool {
        self.now += Duration::from_millis(ms);
        let (now, mut notices) = (self.now, Vec::new());
        self.runner.tick(now);
        let changed = self.input_tick(now, &mut notices);
        notices.extend(self.runner.take_notices());
        self.notices.append(&mut notices);
        changed
    }

    fn world<T>(&self, index: usize, of: impl FnOnce(&mut World) -> T) -> T {
        let capture = self.inputs.capture(index);
        let mut world: MutexGuard<World> = capture.lock().unwrap();
        of(&mut world)
    }

    fn routes(&self) -> Vec<RouteId> {
        self.runner.input_routes().map(|route| route.id).collect()
    }

    fn status(&self, input: &str) -> Option<InputStatus> {
        self.input_states().get(input).map(|state| state.status.clone())
    }

    /// What is wrong with the first cue's input.
    fn problem(&self) -> Option<InputProblem> {
        let view = self.view();
        let info = view.cue_info.get(&view.show.cues[0].id)?;
        info.problems.iter().find_map(|problem| match problem {
            Problem::Cue(CueProblem::Input { why, .. }) => Some(why.clone()),
            _ => None,
        })
    }

    /// Ticks in real time, with a signal at all inputs, until `done`.
    #[track_caller]
    fn play_until(&mut self, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < PATIENCE, "{:?}", self.notices);
            std::thread::sleep(Duration::from_millis(5));
            let passed = Instant::now().saturating_duration_since(self.now).as_millis() as u64;
            let frames = passed as usize * RATE as usize / 1_000;
            for index in 0..self.inputs.count() {
                self.world(index, |world| {
                    for writer in world.writers.values_mut() {
                        writer.push(&vec![0.001; 2 * frames]);
                    }
                });
            }
            self.tick(passed);
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        drop(self.session.take());
        self.writer.flush_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn inputs_are_open_only_while_a_cue_uses_them() {
    let mut rig = Rig::new("inputs-used", &[]);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 0, "patched, but not used");
    rig.use_inputs(&["mic"]);
    rig.tick(10);
    assert_eq!((rig.inputs.count(), rig.status("mic")), (1, Some(InputStatus::Opening)));
    assert!(rig.is_opening_inputs());
    // Undone and done again right away: the device stays open.
    let before = rig.routes();
    rig.use_inputs(&[]);
    rig.tick(500);
    assert_eq!(rig.world(0, |world| world.routes.len()), 0);
    rig.use_inputs(&["mic"]);
    rig.tick(500);
    assert_ne!(rig.routes(), before);
    assert_eq!((rig.inputs.count(), rig.inputs.open()), (1, 1));
    assert_eq!(rig.world(0, |world| world.routes.len()), 1);
    // For good.
    rig.use_inputs(&[]);
    rig.tick(100);
    rig.tick(1_900);
    assert_eq!(rig.inputs.open(), 1);
    rig.tick(100);
    rig.inputs.wait_for_open(0);
    assert!(rig.input_states().is_empty());
}

#[test]
fn inputs_of_one_device_share_a_capture() {
    let mut rig = Rig::new("inputs-shared", &["mic", "line"]);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 1);
    rig.world(0, |world| {
        let device = InputDevice { host: None, device: Some("desk".into()) };
        assert_eq!(world.spec, CaptureSpec { source: CaptureSource::Device(device), sample_rate: RATE });
        let channels: Vec<Channels> = world.opened_with.iter().map(|(_, channels)| *channels).collect();
        assert_eq!(channels, [Channels::mono(1), Channels::mono(2)], "opened with all it needs");
        world.run();
    });
    rig.tick(50);
    assert_eq!(rig.status("line"), Some(InputStatus::Running));
    assert!(rig.world(0, |world| world.readers.is_empty()), "handed in");
    assert!(!rig.is_opening_inputs());
    // Other channels are another route of the same capture, another device is another capture.
    rig.patch([("mic".to_owned(), device("desk", &[3, 4])), ("line".to_owned(), device("other", &[1]))]);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 2);
    let stereo = Channels { left: 3, right: 4 };
    assert_eq!(rig.world(0, |world| world.routes.values().copied().collect::<Vec<_>>()), [stereo]);
    // A gain is no other route.
    let routes = rig.routes();
    let loud = InputPatch { gain_db: 6.0, ..device("desk", &[3, 4]) };
    rig.patch([("mic".to_owned(), loud), ("line".to_owned(), device("other", &[1]))]);
    rig.tick(10);
    assert_eq!(rig.routes(), routes);
}

#[test]
fn a_separate_preview_engine_has_a_reader_of_its_own() {
    let mut rig = Rig::new("inputs-preview", &["mic"]);
    let (output, controller) = AudioOutput::null(RATE, 2, 2);
    rig.preview_output = Some(output);
    let settings = LocalSettings { preview_device: Some("headphones".into()), ..rig.settings.clone() };
    rig.runner.set_settings(settings);
    rig.runner.set_preview_engine(Some(controller));
    rig.tick(10);
    rig.world(0, World::run);
    rig.tick(50);
    let cue = rig.show().cues[0].id;
    let now = rig.now;
    rig.act(Action::Preview(cue), now);
    rig.tick(50);
    let engines: Vec<InputEngine> = rig.runner.input_routes().map(|route| route.engine).collect();
    assert_eq!(engines, [InputEngine::Main, InputEngine::Preview]);
    assert_eq!(rig.inputs.count(), 1);
    assert_eq!(rig.world(0, |world| (world.routes.len(), world.made)), (2, 2));
    assert_eq!(rig.status("mic"), Some(InputStatus::Running));
    // Another preview device: the main engine's reader stays.
    let (output, controller) = AudioOutput::null(RATE, 2, 2);
    rig.runner.set_preview_engine(Some(controller));
    rig.preview_output = Some(output);
    rig.tick(50);
    assert_eq!(rig.world(0, |world| (world.routes.len(), world.made)), (1, 2));
}

#[test]
fn what_is_wrong_with_a_device_reaches_the_cues() {
    let mut rig = Rig::new("inputs-status", &["mic"]);
    rig.tick(10);
    assert_eq!(rig.problem(), None, "it is being opened");
    let id = rig.routes()[0];
    let missing = |name: &str| Detail::AudioInputNotFound { name: name.into() };
    rig.world(0, |world| world.fail(CaptureStatus::NotFound(missing("desk"))));
    assert!(rig.tick(50), "the view is sent again");
    assert_eq!(rig.problem(), Some(InputProblem::NotFound(missing("desk"))));
    assert!(!rig.tick(50), "once");
    rig.world(0, World::run);
    assert!(rig.tick(50));
    assert_eq!(rig.problem(), None);
    let state = rig.input_states()["mic"].clone();
    assert_eq!(state.device.unwrap().device, "Desk");
    // From now on it is known by its name, also in the settings.
    rig.world(0, |world| world.fail(CaptureStatus::NotFound(missing("desk"))));
    rig.tick(50);
    assert_eq!(rig.problem(), Some(InputProblem::NotFound(missing("Desk"))));
    assert_eq!(rig.settings.input_names, BTreeMap::from([("desk".to_owned(), "Desk".to_owned())]));
    rig.world(0, |world| world.fail(CaptureStatus::Failed(Detail::AudioInputDenied)));
    rig.tick(50);
    assert_eq!(rig.problem(), Some(InputProblem::Failed(Detail::AudioInputDenied)));
    rig.world(0, |world| {
        world.run();
        (world.state.silent, world.state.xruns) = (true, 3);
    });
    rig.tick(50);
    assert_eq!(rig.problem(), Some(InputProblem::Silent));
    assert_eq!(rig.input_states()["mic"].xruns, 3);
    // Of one route alone.
    let channel = Detail::AudioInputChannel { channel: 9, channels: 2 };
    rig.world(0, |world| {
        world.state.silent = false;
        world.state.problems.insert(id, channel.clone());
    });
    rig.tick(50);
    assert_eq!(rig.problem(), Some(InputProblem::Failed(channel)));
}

fn program(name: &str) -> InputPatch {
    InputPatch::new(InputSource::Program { name: name.into(), take_over: false })
}

/// A program is a copy, so it is told where it is heard besides; only on the show's output that is twice.
#[test]
fn a_program_that_is_heard_directly_is_told() {
    let mut rig = Rig::new("inputs-direct", &["line"]);
    rig.patch([("line".to_owned(), program("player.exe"))]);
    rig.tick(10);
    rig.world(0, World::run);
    rig.tick(50);
    let on =
        |name: &str| ProgramOutput { name: name.into(), id: format!("wasapi:{name}"), is_default: false };
    let direct = |rig: &Rig| rig.input_states()["line"].direct.clone();
    assert_eq!(direct(&rig), None);
    let before = rig.input_states().clone();
    rig.tick(50);
    assert!(Arc::ptr_eq(&before, rig.input_states()), "nothing new, no new state");
    rig.world(0, |world| world.state.direct.outputs = vec![on("Headset"), on("Speakers")]);
    assert!(!rig.tick(50), "no cue has a problem by that");
    let both = DirectSound::Elsewhere(vec!["Headset".into(), "Speakers".into()]);
    assert_eq!((direct(&rig), rig.problem()), (Some(both), None));
    // The runner is told of an output that the show plays on.
    let output = OutputInfo { device_id: "wasapi:Speakers".into(), ..rig.output.info().clone() };
    let now = rig.now + LOOK;
    let session = rig.session.as_mut().unwrap();
    session.captures.sync(&mut session.runner, &output, now);
    assert_eq!((direct(&rig), rig.problem()), (Some(DirectSound::Doubled), None));
    // Muted is told in place of silent, not for as long as something comes in.
    rig.world(0, |world| world.state.direct = jq_audio::DirectSound { outputs: vec![], muted: true });
    rig.tick(100);
    assert_eq!((rig.status("line"), direct(&rig)), (Some(InputStatus::Running), None));
    rig.world(0, |world| world.state.silent = true);
    rig.tick(50);
    assert_eq!((rig.status("line"), rig.problem()), (Some(InputStatus::Muted), None));
    rig.world(0, |world| world.fail(CaptureStatus::Failed(Detail::AudioDeviceGone)));
    rig.tick(50);
    assert_eq!(direct(&rig), None);
}

#[test]
fn inputs_of_one_program_share_a_capture() {
    let mut rig = Rig::new("inputs-program", &["mic", "line"]);
    rig.patch([("mic".to_owned(), program("Player.exe")), ("line".to_owned(), program("player.EXE "))]);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 1);
    rig.world(0, |world| {
        let source = CaptureSource::Program { name: "player.exe".into(), take_over: false };
        assert_eq!(world.spec, CaptureSpec { source, sample_rate: RATE });
        let channels: Vec<Channels> = world.opened_with.iter().map(|(_, channels)| *channels).collect();
        assert_eq!(channels, [Channels::STEREO; 2]);
        let missing = Detail::AudioProgramNotRunning { name: "player.exe".into() };
        world.fail(CaptureStatus::NotFound(missing));
    });
    rig.tick(50);
    let missing =
        |name: &str| Some(InputProblem::NotFound(Detail::AudioProgramNotRunning { name: name.into() }));
    assert_eq!(rig.problem(), missing("Player.exe"), "as it was patched");
    rig.world(0, World::run);
    rig.tick(50);
    assert_eq!((rig.status("line"), rig.problem()), (Some(InputStatus::Running), None));
    // From now on it goes by the name it gives itself, also in the settings.
    let names = BTreeMap::from([("program:player.exe".to_owned(), "Desk".to_owned())]);
    assert_eq!(rig.settings.input_names, names);
    rig.world(0, |world| {
        world.fail(CaptureStatus::NotFound(Detail::AudioProgramNotRunning { name: "player.exe".into() }));
    });
    rig.tick(50);
    assert_eq!(rig.problem(), missing("Desk"));
    // Another program is another capture; the name goes with the patch.
    rig.patch([("mic".to_owned(), program("browser.exe"))]);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 2);
    assert!(rig.settings.input_names.is_empty());
}

/// Inputs of one program do not fight over it: taken over for one of them it is so for all.
#[test]
fn a_program_is_taken_over_for_all_its_inputs() {
    let mut rig = Rig::new("inputs-taken-over", &["mic", "line"]);
    rig.captures.takes_over = true;
    let taken_over =
        |name: &str| InputPatch::new(InputSource::Program { name: name.into(), take_over: true });
    let source = |rig: &Rig, index| rig.world(index, |world| world.spec.source.clone());
    let of = |take_over| CaptureSource::Program { name: "player.exe".into(), take_over };
    let mic = || ("mic".to_owned(), program("player.exe"));
    rig.patch([mic(), ("line".to_owned(), program("player.exe"))]);
    rig.tick(10);
    assert_eq!((rig.inputs.count(), source(&rig, 0)), (1, of(false)));
    rig.patch([mic(), ("line".to_owned(), taken_over("Player.exe"))]);
    rig.tick(10);
    assert_eq!((rig.inputs.count(), source(&rig, 1)), (2, of(true)));
    assert_eq!(rig.world(1, |world| world.routes.len()), 2);
    assert!(rig.world(0, |world| world.routes.is_empty()));
    rig.tick(2_000);
    rig.inputs.wait_for_open(1);
    // A copy again once none wants it any more.
    rig.patch([mic(), ("line".to_owned(), program("player.exe"))]);
    rig.tick(10);
    assert_eq!((rig.inputs.count(), source(&rig, 2)), (3, of(false)));

    // Where that cannot be done, both are the same.
    let mut rig = Rig::new("inputs-not-taken-over", &["mic", "line"]);
    rig.captures.takes_over = false;
    rig.patch([mic(), ("line".to_owned(), taken_over("player.exe"))]);
    rig.tick(10);
    assert_eq!((rig.inputs.count(), source(&rig, 0)), (1, of(false)));
}

/// A device lost while its cue runs, and back again.
#[test]
fn a_lost_input_is_told_and_that_it_is_back() {
    let mut rig = Rig::new("inputs-lost", &["mic"]);
    rig.tick(10);
    rig.world(0, World::run);
    let cue = rig.show().cues[0].id;
    let now = rig.now;
    rig.act(Action::StartCue(cue), now);
    let told = |of: fn(&Notice) -> bool| move |rig: &mut Rig| rig.notices.iter().any(of);
    let start = Instant::now();
    rig.play_until(|_| start.elapsed() > Duration::from_millis(400));
    rig.notices.clear();
    rig.world(0, |world| world.fail(CaptureStatus::Failed(Detail::AudioDeviceGone)));
    rig.play_until(told(|n| matches!(n, Notice::InputLost { .. })));
    let gone = InputProblem::Failed(Detail::AudioDeviceGone);
    assert!(rig.notices.contains(&Notice::InputLost { input: "Lectern".into(), why: gone }));
    rig.world(0, World::run);
    rig.play_until(told(|n| matches!(n, Notice::InputBack { .. })));
}

#[test]
fn a_refused_reader_is_replaced_but_not_at_once() {
    let mut rig = Rig::new("inputs-refused", &["mic"]);
    rig.tick(10);
    rig.world(0, World::run);
    // A runner whose engine takes nothing any more, as nobody empties its queue.
    let (controller, _mixer) = jq_engine::engine(jq_engine::EngineConfig::new(RATE, 2));
    let mut runner = rig.new_runner(controller);
    let id = runner.input_routes().next().unwrap().id;
    loop {
        let (_, reader) = input_queue(InputSettings::new(RATE, PACKET));
        if !runner.connect_input(id, reader) {
            break;
        }
    }
    let (inputs, now) = (rig.inputs.clone(), rig.now);
    let made = || inputs.capture(0).lock().unwrap().made;
    let output = OutputInfo { sample_rate: RATE, ..OutputInfo::default() };
    let mut sync = |ms| rig.captures.sync(&mut runner, &output, now + Duration::from_millis(ms));
    sync(0);
    let before = made();
    for ms in [10, 20, 60, 90] {
        sync(ms);
        assert_eq!(made(), before, "{ms}");
    }
    sync(100);
    assert_eq!(made(), before + 1);
    // That is refused as well.
    sync(110);
    sync(190);
    assert_eq!(made(), before + 1);
    sync(210);
    assert_eq!(made(), before + 2);
}

#[test]
fn closing_a_show_closes_its_inputs_on_another_thread() {
    let mut rig = Rig::new("inputs-closed", &["mic"]);
    rig.tick(10);
    rig.world(0, World::run);
    rig.tick(50);
    drop(rig.session.take());
    rig.inputs.wait_for_open(0);
    assert_ne!(rig.world(0, |world| world.closed), Some(std::thread::current().id()));
}

/// A new output has a new engine, maybe at another rate.
#[test]
fn a_new_output_gets_new_readers() {
    let mut rig = Rig::new("inputs-reopened", &["mic"]);
    // Of a host of its own: the system's default one may be ALSA, whose inputs leave their card for a new output.
    let source = InputSource::Device { host: Some("Desk".into()), device: None, channels: vec![1] };
    rig.patch([("mic".to_owned(), InputPatch::new(source))]);
    rig.tick(10);
    rig.world(0, World::run);
    rig.tick(50);
    let before = rig.routes();
    rig.reopen_audio(&mut Vec::new());
    assert_eq!(rig.output.info().sample_rate, RATE);
    rig.tick(50);
    assert_ne!(rig.routes(), before);
    assert_eq!(rig.inputs.count(), 1, "the device stays open");
    let routes = rig.routes();
    assert_eq!(rig.world(0, |world| world.routes.keys().copied().collect::<Vec<_>>()), routes);
    assert_eq!(rig.status("mic"), Some(InputStatus::Running));
    assert_eq!(rig.problem(), None);

    (rig.output, _) = AudioOutput::null(44_100, 2, 4);
    rig.tick(50);
    // (That may be before the tick ends, which opens the device again then.)
    rig.inputs.wait_for_closed(0);
    rig.tick(50);
    assert_eq!((rig.inputs.count(), rig.inputs.open()), (2, 1));
    assert_eq!(rig.world(1, |world| world.spec.sample_rate), 44_100);
}

#[test]
fn inputs_that_are_tried_are_open_until_the_trial_ends() {
    let mut rig = Rig::new("inputs-tried", &[]);
    let tried: InputPatches = [("mic".to_owned(), device("other", &[1]))].into();
    rig.hear_inputs(Some(tried));
    rig.tick(10);
    assert_eq!(rig.inputs.open(), 1);
    rig.world(0, World::run);
    rig.tick(50);
    assert_eq!(rig.status("mic"), Some(InputStatus::Running));
    assert!(rig.settings.input_names.is_empty(), "not set");
    rig.hear_inputs(None);
    rig.tick(10);
    rig.tick(2_000);
    rig.inputs.wait_for_open(0);
    // Applied: its name is known already.
    rig.patch([("mic".to_owned(), device("other", &[1]))]);
    assert_eq!(rig.settings.input_names.get("other").map(String::as_str), Some("Desk"));
}

#[test]
fn an_asio_output_gets_the_drivers_inputs_only_for_inputs_on_it() {
    let output = |host: Option<&str>, device: Option<&str>| OutputSpec {
        host: host.map(str::to_owned),
        device: device.map(str::to_owned),
        ..OutputSpec::default()
    };
    let input = |host: Option<&str>, device: Option<&str>| InputSource::Device {
        host: host.map(str::to_owned),
        device: device.map(str::to_owned),
        channels: vec![1],
    };
    let desk = output(Some("ASIO"), Some("asio:Desk"));
    assert!(!needs_asio_inputs(&desk, &[]), "as before without live inputs");
    assert!(needs_asio_inputs(&desk, &[input(None, Some("asio:Desk"))]));
    assert!(needs_asio_inputs(&desk, &[input(Some("WASAPI"), None), input(Some("ASIO"), None)]));
    assert!(needs_asio_inputs(&output(Some("ASIO"), None), &[input(Some("ASIO"), Some("asio:Desk"))]));
    assert!(!needs_asio_inputs(&desk, &[input(Some("ASIO"), Some("asio:Other"))]), "another driver");
    assert!(!needs_asio_inputs(&desk, &[input(None, None), input(Some("WASAPI"), Some("Desk"))]));
    let program = InputSource::Program { name: "player.exe".into(), take_over: false };
    assert!(!needs_asio_inputs(&desk, &[program]));
    assert!(!needs_asio_inputs(&output(None, None), &[input(Some("ASIO"), None)]), "it is alone there");
}

/// A live input on the output's driver, which runs without its inputs.
#[test]
fn an_asio_output_is_opened_again_for_its_inputs_once_and_when_nothing_plays() {
    let mut rig = Rig::new("inputs-asio", &["mic"]);
    rig.tick(10);
    // (Neither is there, so what is opened again is silent; a new engine has new routes.)
    rig.settings.host = Some("ASIO".into());
    rig.settings.device = Some("asio:none such".into());
    let mic = InputPatch::new(InputSource::Device {
        host: Some("ASIO".into()),
        device: Some("asio:none such".into()),
        channels: vec![1],
    });
    rig.settings.input_routing = [("mic".to_owned(), mic)].into();
    let settings = rig.settings.clone();
    rig.runner.set_settings(settings);
    rig.settings.show_mode = true;
    rig.tick(10);
    let before = rig.routes();
    rig.tick(10_000);
    assert_eq!(rig.routes(), before, "in show mode a GO comes first");
    rig.settings.show_mode = false;
    let (cue, now) = (rig.show().cues[0].id, rig.now);
    rig.act(Action::StartCue(cue), now);
    rig.tick(10);
    rig.tick(10_000);
    assert_eq!(rig.routes(), before, "a cue runs");
    let now = rig.now;
    rig.act(Action::Panic, now);
    let start = Instant::now();
    while !rig.runner.is_quiet() {
        assert!(start.elapsed() < PATIENCE);
        std::thread::sleep(Duration::from_millis(5));
        rig.tick(5);
    }
    rig.tick(1_900);
    assert_eq!(rig.routes(), before, "it has only just ended");
    assert!(rig.tick(2_000));
    rig.tick(50);
    let after = rig.routes();
    assert_ne!(after, before);
    assert!(rig.asio_inputs);
    // As if the driver ran without them all the same.
    rig.audio_error = None;
    rig.tick(10_000);
    rig.tick(10_000);
    assert_eq!(rig.routes(), after, "not again and again");
}

/// Of what the show's cues use, not of all that is patched.
#[test]
fn only_inputs_in_use_or_tried_count() {
    let patches: InputPatches =
        [("mic".to_owned(), device("a", &[1])), ("line".to_owned(), device("b", &[1]))].into();
    let show = Show {
        inputs: vec![Input::new("mic", "Lectern"), Input::new("line", "Player")],
        cues: vec![Cue::new(CueKind::Live(LiveCue::new("mic")))],
        ..Show::default()
    };
    let settings = LocalSettings { input_routing: patches.clone(), ..LocalSettings::default() };
    let sources: Vec<_> = wanted_sources(&show, &settings, None).collect();
    assert_eq!(sources, [&patches["mic"].source]);
    let tried: InputPatches = [("line".to_owned(), device("c", &[1]))].into();
    let sources: Vec<_> = wanted_sources(&show, &settings, Some(&tried)).collect();
    assert_eq!(sources, [&tried["line"].source]);
}

#[test]
fn the_shows_inputs_are_checked_and_undone() {
    let mut rig = Rig::new("inputs-edited", &["mic", "gone"]);
    let mut set = |inputs: Vec<Input>| rig.edit(EditOp::SetInputs { inputs }, &mut Vec::new());
    let mic = || Input::new("mic", "Lectern");
    let id = |id: &str| Err(AppError::InputId { id: id.into() }.into());
    assert_eq!(set(vec![mic(), mic()]), id("mic"));
    assert_eq!(set(vec![mic(), Input::new(" ", "A")]), id(" "));
    assert_eq!(set(vec![mic(), Input::new("a", " ")]), Err(AppError::InputName.into()));
    assert!(matches!(
        set(vec![Input::new("line", "Player")]),
        Err(Error::App(AppError::InputInUse { input, .. })) if input == "Lectern"
    ));
    // The unused one may go, two may have the same name, and a cue may name one that never was.
    set(vec![Input::new("mic", "Pulpit"), Input::new("a", "Pulpit")]).unwrap();
    assert_eq!(rig.show().input_name("mic"), "Pulpit");
    rig.edit(EditOp::Undo, &mut Vec::new()).unwrap();
    assert_eq!(rig.show().inputs, [mic(), Input::new("line", "Player")]);

    let many = |count: usize| (0..count).map(|n| Input::new(format!("in{n}"), "In")).collect::<Vec<_>>();
    let too_many = Err(AppError::TooManyInputs { max: 32 }.into());
    let mut show = Show::default();
    assert_eq!(crate::session::checks::check_inputs(&show, &many(32)), Ok(()));
    assert_eq!(crate::session::checks::check_inputs(&show, &many(33)), too_many);
    show.inputs = many(35);
    assert_eq!(crate::session::checks::check_inputs(&show, &many(34)), Ok(()));
    assert_eq!(crate::session::checks::check_inputs(&show, &many(36)), too_many);
}

#[test]
fn patches_are_checked_before_they_are_set() {
    let mut rig = Rig::new("inputs-patched", &[]);
    let mut set = |patch: InputPatch| {
        let settings =
            LocalSettings { input_routing: [("mic".to_owned(), patch)].into(), ..rig.settings.clone() };
        rig.set_settings(settings, &mut Vec::new())
    };
    let input = || "Lectern".to_owned();
    for channels in [&[][..], &[1, 2, 3]] {
        assert_eq!(set(device("a", channels)), Err(AppError::InputChannels { input: input() }.into()));
    }
    assert_eq!(set(device("a", &[1, 0])), Err(AppError::ChannelsFromOne.into()));
    for gain_db in [-41.0, 40.5, f64::NAN] {
        let refused = AppError::InputGain { input: input(), min: -40.0, max: 40.0 };
        assert_eq!(set(InputPatch { gain_db, ..device("a", &[1]) }), Err(refused.into()));
    }
    assert_eq!(set(program(" ")), Err(AppError::InputProgram { input: input() }.into()));
    set(program("player.exe")).unwrap();
    set(device("a", &[2, 1])).unwrap();
}

#[test]
fn inputs_leave_the_card_before_the_output_is_opened_again() {
    let mut rig = Rig::new("inputs-leave", &["mic", "line"]);
    let on = |host: &str| {
        let channels = vec![1];
        InputPatch::new(InputSource::Device {
            host: Some(host.into()),
            device: Some("desk".into()),
            channels,
        })
    };
    rig.patch([("mic".to_owned(), on("ALSA")), ("line".to_owned(), on("PulseAudio"))]);
    rig.tick(100);
    rig.inputs.wait_for_open(2);
    let opened = rig.inputs.count();
    rig.captures.leave_devices();
    // Without waiting: the output is opened next.
    let closed: Vec<bool> =
        (0..opened).map(|i| rig.inputs.capture(i).lock().unwrap().closed.is_some()).collect();
    let is_alsa = |i: usize| {
        let world = rig.inputs.capture(i);
        let world = world.lock().unwrap();
        matches!(&world.spec.source, CaptureSource::Device(device) if device.host.as_deref() == Some("ALSA"))
    };
    let expected: Vec<bool> = (0..opened).map(is_alsa).collect();
    assert_eq!(closed, expected);
    assert!(expected.contains(&true) && expected.contains(&false));
    rig.tick(100);
    rig.inputs.wait_for_open(2);
}

/// Of the other computer's tone and of this one's.
const TONES: (f64, f64) = (jq_audio::BACKUP_TONE, jq_audio::PRIMARY_TONE);

fn tone_on(channel: u16) -> Option<InputSource> {
    Some(InputSource::Device { host: None, device: Some("desk".into()), channels: vec![channel] })
}

impl Rig {
    /// Real time passes with `sound` on the channels of the desk (at a frame's time in seconds), until `done`.
    #[track_caller]
    fn hears_until(&mut self, sound: impl Fn(f64) -> [f32; 3], mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        let mut frame = 0u32;
        while !done(self) {
            assert!(start.elapsed() < PATIENCE, "{:?}", self.captures.tone());
            std::thread::sleep(Duration::from_millis(5));
            let passed = Instant::now().saturating_duration_since(self.now).as_millis() as u64;
            let frames = passed as u32 * RATE / 1_000;
            let samples: Vec<f32> =
                (frame..frame + frames).flat_map(|at| sound(f64::from(at) / f64::from(RATE))).collect();
            frame += frames;
            self.inputs.feed(&samples, 3);
            self.tick(passed);
        }
    }

    fn hears(&self) -> (jq_audio::Sense, bool) {
        self.captures.tone().map(|tone| (tone.heard.other, tone.unsure)).unwrap()
    }
}

fn sine(frequency: f64, at: f64) -> f32 {
    (0.01 * (std::f64::consts::TAU * frequency * at).sin()) as f32
}

#[test]
fn the_pilot_tone_comes_in_beside_the_cues_inputs() {
    let mut rig = Rig::new("inputs-tone", &["mic"]);
    rig.captures.listen(tone_on(3), TONES);
    rig.tick(10);
    assert_eq!(rig.inputs.count(), 1, "one device for both");
    assert_eq!(rig.world(0, |world| world.opened_with.len()), 2);
    assert_eq!(rig.captures.tone().unwrap().input.status, InputStatus::Opening);
    rig.hears_until(|at| [0.1, 0.0, sine(TONES.0, at)], |rig| rig.hears() == (Sense::Heard, false));
    assert_eq!(rig.status("mic"), Some(InputStatus::Running));
    assert_eq!(rig.input_states().len(), 1, "the tone is no input of the show");
    // The input goes on without the cue, and the same way to listen changes nothing.
    rig.use_inputs(&[]);
    rig.captures.listen(tone_on(3), TONES);
    rig.hears_until(|at| [0.0, 0.0, sine(TONES.0, at)], |rig| rig.hears() == (Sense::Heard, false));
    // On another channel it has yet to be heard.
    rig.captures.listen(tone_on(1), TONES);
    assert_eq!(rig.hears().0, Sense::Never);
    rig.hears_until(|at| [sine(TONES.0, at), 0.0, 0.0], |rig| rig.hears().0 == Sense::Heard);
    assert_eq!(rig.inputs.count(), 1);
    rig.captures.listen(None, TONES);
    assert!(rig.captures.tone().is_none());
    rig.tick(10);
    rig.tick(2_000);
    rig.inputs.wait_for_open(0);
}

/// A device that opens late may still give a reader for the tone, though that is listened for on another one by now.
#[test]
fn the_tone_is_not_taken_from_a_device_chosen_before() {
    let mut rig = Rig::new("inputs-tone-late", &["mic"]);
    rig.captures.listen(tone_on(3), TONES);
    rig.tick(10);
    let other = InputSource::Device { host: None, device: Some("other".into()), channels: vec![3] };
    rig.captures.listen(Some(other), TONES);
    let tone = |at: f64| [0.0, 0.0, sine(TONES.0, at)];
    rig.hears_until(tone, |rig| rig.hears() == (Sense::Heard, false));
    let (_writer, late) = input_queue(InputSettings::new(RATE, PACKET));
    rig.world(0, |world| world.readers.push((TONE, late)));
    let until = Instant::now() + Duration::from_millis(500);
    rig.hears_until(tone, |rig| {
        assert_eq!(rig.hears().0, Sense::Heard);
        Instant::now() >= until
    });
}

#[test]
fn a_tone_that_is_missing_with_the_input_in_question_says_nothing() {
    let mut rig = Rig::new("inputs-tone-unsure", &[]);
    rig.captures.listen(tone_on(3), TONES);
    rig.hears_until(|at| [0.0, 0.0, sine(TONES.0, at)], |rig| rig.hears() == (Sense::Heard, false));
    // Nothing at all comes in: the device is muted, or its cable is out. On its other channels there is still sound.
    rig.hears_until(|_| [0.0; 3], |rig| rig.hears() == (Sense::Gone, true));
    rig.hears_until(|_| [0.01, 0.0, 0.0], |rig| rig.hears() == (Sense::Gone, false));
    // Dropouts just before.
    rig.hears_until(|at| [0.0, 0.0, sine(TONES.0, at)], |rig| rig.hears() == (Sense::Heard, false));
    rig.world(0, |world| world.state.xruns += 1);
    rig.hears_until(|_| [0.01, 0.0, 0.0], |rig| rig.hears() == (Sense::Gone, true));
    rig.hears_until(|_| [0.01, 0.0, 0.0], |rig| rig.hears() == (Sense::Gone, false));
    // The device is gone, and back.
    rig.world(0, |world| world.fail(CaptureStatus::Opening));
    rig.tick(50);
    assert!(rig.hears().1);
    rig.hears_until(|at| [0.0, 0.0, sine(TONES.0, at)], |rig| rig.hears() == (Sense::Heard, false));
}
