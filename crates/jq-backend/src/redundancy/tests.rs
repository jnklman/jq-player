//! Two whole show threads in one process, over the simulated network and with silent outputs.

use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc;
use std::thread::JoinHandle;

use jq_core::keys::ControlAction;
use jq_core::{Action, Control, LevelMeter, LocalSettings, NewShowOptions, PeakCache, TakeoverMode};
use jq_link::sim::{Machine, Network};
use jq_show::{Cue, CueId, CueKind, NetDevice, OscMessage};

use super::*;
use crate::backend::{self, EventSink, RuntimeState, ShowEvent};
use crate::channel::Backend;
use crate::language::LanguageInfo;
use crate::recent::RecentShows;
use crate::remote::{self, Hub, Registry, Remote};
use crate::session::{EditOp, FakeInputs, ShowView, WorkingEvent};
use crate::testing::tempdir;

mod anything;
mod copies;
mod failures;
mod joining;
mod media;
mod tone;
mod working;

const PATIENCE: Duration = Duration::from_secs(20);

/// For show threads that work alone.
pub(crate) fn alone(dir: &Path) -> Services {
    Services {
        file: dir.join("redundancy.json"),
        copies: dir.join("copies"),
        opener: Arc::new(Tcp),
        pretence: Arc::default(),
    }
}

/// The network, whose time goes with the real one.
struct Lan {
    network: Network<Message, Beat>,
    over: Arc<AtomicBool>,
    clock: Option<JoinHandle<()>>,
}

impl Lan {
    fn new() -> Self {
        let start = Instant::now();
        let network = Network::new(start, 1);
        let over = Arc::new(AtomicBool::new(false));
        let (runs, stop) = (network.clone(), over.clone());
        let clock = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
                runs.advance(Instant::now().saturating_duration_since(runs.now()));
            }
        });
        Self { network, over, clock: Some(clock) }
    }
}

impl Drop for Lan {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        let _ = self.clock.take().unwrap().join();
    }
}

/// What a show thread has told last.
#[derive(Default)]
struct Told {
    state: RuntimeState,
    view: Option<Box<ShowView>>,
    notices: Vec<Notice>,
}

struct Sink(Arc<Mutex<Told>>);

impl EventSink for Sink {
    fn show(&self, event: ShowEvent) {
        self.0.lock().unwrap().view = event.view;
    }
    fn state(&self, state: &RuntimeState) {
        self.0.lock().unwrap().state = state.clone();
    }
    fn working(&self, _: WorkingEvent) {}
    fn meters(&self, _: Vec<LevelMeter>) {}
    fn notice(&self, notice: Notice) {
        self.0.lock().unwrap().notices.push(notice);
    }
    fn control(&self, _: ControlAction) {}
    fn osc_on_selected(&self, _: jq_core::osc::Message) {}
    fn language(&self, _: &LanguageInfo) {}
}

/// One start of the program on a computer whose files are in `dir`.
struct Computer {
    dir: PathBuf,
    machine: Machine<Message, Beat>,
    backend: Backend,
    told: Arc<Mutex<Told>>,
    writer: Writer,
    pretence: pulse::Pretence,
    inputs: FakeInputs,
}

impl Drop for Computer {
    /// Not waited for: a test may have it hang.
    fn drop(&mut self) {
        let _ = self.backend.send(Request::End);
    }
}

fn start(lan: &Lan, host: &str, dir: &Path) -> Computer {
    std::fs::create_dir_all(dir).unwrap();
    let settings_file = dir.join("settings.json");
    if !settings_file.exists() {
        // No device has that name, so nothing is ever heard. (The language is that of all tests.)
        let settings = r#"{"device": "@silent", "go_lockout": 0.0, "language": "en"}"#;
        std::fs::write(&settings_file, settings).unwrap();
    }
    let (writer, writes) = Writer::spawn();
    let pretence = pulse::Pretence::default();
    let inputs = FakeInputs::default();
    let services = backend::Services {
        settings_file,
        peaks: Arc::new(PeakCache::disabled()),
        writer: writer.clone(),
        libraries: Arc::new(crate::library::Libraries::bundled()),
        recent: Arc::new(RecentShows::default()),
        hub: Hub::default(),
        inputs: Arc::new(inputs.clone()),
        displays: Arc::new(|_| {}),
        redundancy: Services {
            file: dir.join("redundancy.json"),
            copies: dir.join("copies"),
            opener: Arc::new(lan.network.machine(host)),
            pretence: pretence.clone(),
        },
    };
    let told = Arc::<Mutex<Told>>::default();
    let previews = Arc::new(remote::Previews::new(dir.join("previews")));
    let tx = backend::spawn(Sink(told.clone()), services, writes, move |backend| {
        let assets = Arc::new(|_: &str| None);
        let shared = remote::Shared::new(backend, Hub::default(), Registry::detached(), assets, previews);
        Remote::new(shared, Arc::new(|_| {}))
    });
    Computer {
        dir: dir.into(),
        machine: lan.network.machine(host),
        backend: Backend::new(tx),
        told,
        writer,
        pretence,
        inputs,
    }
}

impl Computer {
    /// Waits until what it has told is as `done` wants it.
    #[track_caller]
    fn until(&self, what: &str, done: impl Fn(&Told) -> bool) {
        let start = Instant::now();
        while !done(&self.told.lock().unwrap()) {
            if start.elapsed() > PATIENCE {
                let told = self.told.lock().unwrap();
                let view = told.view.as_ref().map(|view| (&view.name, view.show.cues.len()));
                panic!(
                    "{what}: {:#?}\n{view:?}\n{:?}\n{:?}",
                    told.state.redundancy, told.notices, told.state.run
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn until_state(&self, what: &str, done: impl Fn(&RedundancyState) -> bool) {
        self.until(what, |told| done(&told.state.redundancy));
    }

    #[track_caller]
    fn until_phase(&self, phase: Phase) {
        self.until_state(&format!("{phase:?}"), |state| state.phase == phase);
    }

    #[track_caller]
    fn until_cues(&self, cues: &[CueId]) {
        self.until("the cues", |told| {
            let has = told.view.iter().flat_map(|view| &view.show.cues).map(|cue| cue.id);
            told.view.is_some() && has.eq(cues.iter().copied())
        });
    }

    #[track_caller]
    fn until_runs(&self, cue: CueId, runs: bool) {
        self.until(&format!("running: {runs}"), |told| {
            told.state.run.fading.iter().any(|fading| fading.cue == cue) == runs
        });
    }

    fn state(&self) -> Arc<RedundancyState> {
        self.told.lock().unwrap().state.redundancy.clone()
    }

    fn has_notice(&self, of: impl Fn(&Notice) -> bool) -> bool {
        self.told.lock().unwrap().notices.iter().any(of)
    }

    fn call(&self, call: Call) -> Result<(), Error> {
        self.backend.ask_blocking(|reply| Request::Redundancy(call, reply), PATIENCE)
    }

    fn become_role(&self, role: RedundancyRole) {
        let address = (role == RedundancyRole::Backup).then(|| "primary".into());
        self.call(Call::Set(RedundancySettings { role, address, ..Default::default() })).unwrap();
    }

    fn mode(&self, takeover: TakeoverMode) {
        self.until("its settings", |told| {
            told.view.as_ref().is_some_and(|view| view.settings.redundancy.role == told.state.redundancy.role)
        });
        let settings = RedundancySettings { takeover, ..self.settings().redundancy };
        self.call(Call::Set(settings)).unwrap();
    }

    fn pretend(&self, change: impl FnOnce(&mut pulse::Pretended)) {
        change(&mut self.pretence.lock().unwrap());
    }

    fn edit(&self, op: EditOp) -> Result<u64, Error> {
        self.backend.ask_blocking(|reply| Request::Edit(Box::new(op), reply), PATIENCE)
    }

    fn act(&self, action: Action) {
        self.backend.send(Request::Action(action)).unwrap();
    }

    fn new_show(&self, name: &str) {
        let options = Box::new(NewShowOptions { dir: Some(self.dir.clone()), ..Default::default() });
        let request = |reply| Request::New { name: name.into(), options, reply };
        self.backend.ask_blocking(request, PATIENCE).unwrap();
    }

    /// Leaves show mode, in which a backup's show opens.
    fn edits(&self) {
        self.backend.ask_blocking(|reply| Request::SetShowMode(false, reply), PATIENCE).unwrap();
    }

    fn cues(&self) -> Vec<Cue> {
        self.told.lock().unwrap().view.as_ref().unwrap().show.cues.clone()
    }

    /// The cues the show thread has now. What it told last may be behind that for a moment: of one change it tells the state
    /// first, then the show.
    fn present_cues(&self) -> Vec<Cue> {
        self.backend.ask_blocking(Request::View, PATIENCE).unwrap().view.unwrap().show.cues
    }

    /// Adds a cue that runs for a minute.
    fn add_wait(&self) -> CueId {
        self.edit(EditOp::AddWait { index: None, group: None }).unwrap();
        let mut cue = self.cues().last().unwrap().clone();
        let CueKind::Wait(wait) = &mut cue.kind else { panic!() };
        wait.duration = 60.0;
        cue.follow = jq_show::Follow::default();
        let id = cue.id;
        self.edit(EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        id
    }

    /// Waits until the version that gave way is kept, and returns where.
    #[track_caller]
    fn until_kept(&self) -> PathBuf {
        let kept = |notice: &Notice| match notice {
            Notice::VersionKept { file, folder } => Some(folder.join(file)),
            _ => None,
        };
        self.until("kept", |told| told.notices.iter().any(|notice| kept(notice).is_some()));
        self.told.lock().unwrap().notices.iter().find_map(kept).unwrap()
    }

    fn settings(&self) -> LocalSettings {
        self.told.lock().unwrap().view.as_ref().unwrap().settings.clone()
    }

    fn set(&self, change: impl Fn(&mut LocalSettings)) {
        let mut settings = self.settings();
        change(&mut settings);
        self.backend.ask_blocking(|reply| Request::SetSettings(Box::new(settings), reply), PATIENCE).unwrap();
    }

    /// The show `name` as it is in the file.
    fn file(&self, name: &str) -> Show {
        self.writer.flush_all();
        ShowFile::load(&self.dir.join(name).join(format!("{name}.jqshow"))).unwrap().show
    }

    /// The program is gone from one moment to the next, with what the disk has at that moment.
    fn crash(self) -> PathBuf {
        self.machine.crash();
        self.writer.flush_all();
        self.dir.clone()
    }
}

fn ids(show: &Show) -> Vec<CueId> {
    show.cues.iter().map(|cue| cue.id).collect()
}

struct Pair {
    primary: Computer,
    backup: Computer,
    lan: Lan,
    dir: PathBuf,
}

/// Two that are paired, the backup following the primary's show with two wait cues.
fn pair(name: &str) -> (Pair, Vec<CueId>) {
    pair_in(tempdir(&format!("redundancy-{name}")))
}

fn pair_in(dir: PathBuf) -> (Pair, Vec<CueId>) {
    let lan = Lan::new();
    let primary = start(&lan, "primary", &dir.join("primary"));
    let backup = start(&lan, "backup", &dir.join("backup"));
    primary.new_show("Hamlet");
    let cues = vec![primary.add_wait(), primary.add_wait()];
    primary.act(Action::SetPlayhead(cues[0]));
    primary.become_role(RedundancyRole::Primary);
    backup.become_role(RedundancyRole::Backup);
    backup.until_state("not paired", |state| state.lacks == [NotReady::NotPaired]);
    primary.call(Call::ShowCode(true)).unwrap();
    primary.until_state("a code", |state| state.pairing_code.is_some());
    backup.call(Call::Pair(primary.state().pairing_code.clone().unwrap())).unwrap();
    let pair = Pair { primary, backup, lan, dir };
    pair.follows(&cues);
    assert_eq!(pair.primary.state().pairing_code, None);
    (pair, cues)
}

impl Pair {
    #[track_caller]
    fn follows(&self, cues: &[CueId]) {
        self.backup.until_phase(Phase::Following);
        self.backup.until_cues(cues);
    }

    fn end(self) {
        for computer in [&self.primary, &self.backup] {
            assert!(!computer.has_notice(|notice| *notice == Notice::InternalError));
            // No show of the test goes on in the background.
            computer.machine.crash();
            computer.writer.flush_all();
        }
        drop(self.lan);
        let _ = std::fs::remove_dir_all(self.dir);
    }
}

#[test]
fn the_backup_gets_the_show_and_does_what_the_primary_does() {
    let (pair, mut cues) = pair("follows");
    let (primary, backup) = (&pair.primary, &pair.backup);
    // (The outputs of the test are silent ones.)
    backup.until_state("ready", |state| state.lacks == [NotReady::NoAudio]);
    primary.until_state("told so", |state| {
        state.peer.as_ref().is_some_and(|peer| peer.lacks == Some(vec![NotReady::NoAudio]))
    });
    assert!(backup.state().unsaved_there);

    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    assert_eq!(backup.state().last_go.unwrap().cue, cues[0]);
    // An edit while it runs, and what is done after it.
    cues.push(primary.add_wait());
    backup.until_cues(&cues);
    primary.act(Action::StartCue(cues[2]));
    backup.until_runs(cues[2], true);
    backup.until_runs(cues[0], true);
    primary.act(Action::StopAll);
    backup.until_runs(cues[0], false);
    primary.edit(EditOp::Undo).unwrap();
    primary.edit(EditOp::Undo).unwrap();
    backup.until_cues(&cues[..2]);
    primary.backend.ask_blocking(|reply| Request::Rename("Macbeth".into(), reply), PATIENCE).unwrap();
    backup.until("the new name", |told| told.view.as_ref().is_some_and(|view| view.show.name == "Macbeth"));

    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    backup.until_state("saved there", |state| !state.unsaved_there);
    // Nothing of it is among this computer's own shows.
    let settings = LocalSettings::load_general(&backup.dir.join("settings.json")).unwrap();
    assert_eq!(settings.last_show, None);
    assert!(!backup.told.lock().unwrap().view.as_ref().unwrap().dirty);

    // Another show there is another one here, and none is none.
    primary.new_show("Lear");
    let cue = primary.add_wait();
    backup.until_cues(&[cue]);
    backup.until_phase(Phase::Following);
    primary.act(Action::SetPlayhead(cue));
    primary.act(Action::Go);
    backup.until_runs(cue, true);
    primary.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    backup.until("closed", |told| told.view.is_none());
    backup.until_state("no show", |state| state.lacks.contains(&NotReady::NoShow));
    pair.end();
}

#[test]
fn edits_in_a_row_all_arrive() {
    let (pair, mut cues) = pair("edits");
    pair.lan.network.set_delay(Duration::from_millis(10), Duration::from_millis(10));
    for i in 0..30 {
        pair.primary.edit(EditOp::AddWait { index: Some(0), group: None }).unwrap();
        cues.insert(0, pair.primary.cues()[0].id);
        if i % 7 == 0 {
            pair.primary.act(Action::StartCue(cues[0]));
        }
    }
    pair.follows(&cues);
    pair.end();
}

#[test]
fn the_backup_does_nothing_by_itself() {
    let (pair, cues) = pair("gate");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let is_backup = || Error::from(AppError::IsBackup);
    let refused = backup.state().refused;
    backup.act(Action::Go);
    backup.act(Action::StopAll);
    backup.backend.send(Request::Control(Control::FadeAll { time: 0.0 })).unwrap();
    backup.until_state("three refused", |state| state.refused == refused + 3);
    backup.act(Action::StopPreview);
    assert_eq!(backup.edit(EditOp::Delete { ids: cues.clone() }), Err(is_backup()));
    let ask = |make: fn(Reply) -> Request| backup.backend.ask_blocking(make, PATIENCE);
    assert_eq!(ask(Request::Save), Err(is_backup()));
    assert_eq!(ask(|reply| Request::SetShowMode(false, reply)), Err(is_backup()));
    let go = |by: &Computer| {
        let line = Box::new(jq_core::command::parse("go").unwrap().ok().unwrap());
        by.backend.ask_blocking(|reply| Request::Command(line, Vec::new(), reply), PATIENCE)
    };
    assert_eq!(go(backup).err(), Some(is_backup()));
    let osc = |address: &str| {
        let message = (address.to_owned(), Vec::new());
        backup.backend.send(Request::Osc(vec![message], Arc::new(()))).unwrap();
    };
    osc("/go");
    osc("/nothing");
    backup.until_state("OSC too", |state| state.refused == refused + 4);
    assert_eq!(backup.cues().len(), 2);
    assert!(backup.told.lock().unwrap().state.run.fading.is_empty());

    // OSC takes over.
    osc("/takeOver");
    backup.until_phase(Phase::Leading);
    primary.until_phase(Phase::Following);
    assert!(go(primary).is_err_and(|e| e == AppError::IsBackup.into()));
    assert!(go(backup).unwrap().is_ok());
    backup.until_runs(cues[0], true);
    pair.end();
}

/// Closing the show on the backup parts the two; the primary goes on, and the pairing holds.
#[test]
fn closing_the_show_on_the_backup_disconnects_it() {
    let (pair, cues) = pair("close-backup");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    backup.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    backup.until("closed", |told| told.view.is_none());
    backup.until_state("alone", |state| {
        state.role == RedundancyRole::Standalone && state.link == LinkState::Off && state.paired
    });
    primary.until_state("without a backup", |state| state.link != LinkState::Connected);
    assert_eq!(primary.state().phase, Phase::Leading);
    primary.until_runs(cues[0], true);
    backup.writer.flush_all();
    let settings = LocalSettings::load_general(&backup.dir.join("settings.json")).unwrap();
    assert_eq!((settings.redundancy.role, settings.last_show), (RedundancyRole::Standalone, None));

    backup.become_role(RedundancyRole::Backup);
    pair.follows(&cues);
    pair.end();
}

#[test]
fn shared_settings_count_on_the_backup_but_are_not_its_own() {
    let (pair, cues) = pair("settings");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let own = |of: &Computer| {
        of.writer.flush_all();
        LocalSettings::load_general(&of.dir.join("settings.json")).unwrap()
    };
    let before = own(backup).fade_all;
    primary.set(|settings| settings.fade_all = 7.5);
    backup.until("the primary's time", |told| {
        told.view.as_ref().is_some_and(|view| view.settings.fade_all == 7.5)
    });
    assert_eq!(own(backup).fade_all, before);
    // Its own settings can be changed, those of both cannot.
    backup.set(|settings| (settings.fade_all, settings.preview_channel) = (3.0, Some(2)));
    assert_eq!((backup.settings().fade_all, own(backup).fade_all), (7.5, before));
    assert_eq!(own(backup).preview_channel, Some(2));
    assert_eq!(own(backup).device.as_deref(), Some("@silent"));
    // They stay after a takeover.
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::Following);
    backup.edits();
    backup.edit(EditOp::Delete { ids: cues }).unwrap();
    assert_eq!((backup.settings().fade_all, own(backup).fade_all), (7.5, before));
    // Alone again it has its own.
    backup.become_role(RedundancyRole::Standalone);
    backup.until("its own", |told| told.view.as_ref().is_some_and(|view| view.settings.fade_all == before));
    backup.set(|_| {});
    assert_eq!(own(backup).fade_all, before);
    pair.end();
}

#[test]
fn a_takeover_with_the_link_and_back() {
    let (pair, mut cues) = pair("takeover");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let no_takeover = Err(AppError::NothingToTakeOver.into());
    assert_eq!(primary.call(Call::TakeOver { by_control: false }), no_takeover);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    backup.call(Call::TakeOver { by_control: true }).unwrap();
    primary.until_phase(Phase::Following);
    assert!(primary.has_notice(|notice| matches!(notice, Notice::StoodDown { .. })));
    // Both play on; only one is operated.
    backup.until_runs(cues[0], true);
    primary.until_runs(cues[0], true);
    primary.act(Action::Go);
    primary.until_state("refused", |state| state.refused == 1);
    // The one that was taken over from has become the backup by itself.
    assert_eq!(
        (primary.state().role, backup.state().role),
        (RedundancyRole::Backup, RedundancyRole::Primary)
    );
    backup.act(Action::Go);
    backup.until_runs(cues[1], true);
    primary.until_runs(cues[1], true);
    backup.edits();
    cues.push(backup.add_wait());
    primary.until_cues(&cues);
    pair.lan.network.stall(true);
    primary.until_phase(Phase::OnItsOwn);
    cues.push(backup.add_wait());
    let (check, checked) = mpsc::channel();
    backup.backend.send(Request::CloseCheck(check)).unwrap();
    let checked = checked.recv_timeout(PATIENCE).unwrap().unwrap();
    assert!(checked.dirty && checked.other_lacks_changes);
    // Save saves this computer's copy.
    backup.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    assert_eq!(primary.cues().len(), 3);
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    primary.until_phase(Phase::Following);
    primary.until_cues(&cues);
    backup.act(Action::StopAll);
    backup.act(Action::StartCue(cues[2]));
    primary.until_runs(cues[2], true);
    let role = |of: &Computer| {
        of.writer.flush_all();
        LocalSettings::load_general(&of.dir.join("settings.json")).unwrap().redundancy.role
    };
    assert_eq!((role(primary), role(backup)), (RedundancyRole::Backup, RedundancyRole::Primary));
    // What it had is kept beside it.
    assert_eq!(primary.file("Hamlet").cues.len(), 0, "its file is as it was saved last");
    pair.end();
}

#[test]
fn a_backup_plays_on_after_a_crash_and_takes_over() {
    let (pair, mut cues) = pair("crash");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    let primary = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    assert!(!backup.state().lacks.is_empty());
    backup.until_runs(cues[0], true);
    backup.call(Call::TakeOver { by_control: true }).unwrap();
    backup.until_phase(Phase::Leading);
    backup.act(Action::Go);
    backup.until_runs(cues[1], true);
    backup.edits();
    cues.push(backup.add_wait());

    // The primary is back with the show as it was saved, and stands down.
    let primary = start(&lan, "primary", &primary);
    let file = primary.dir.join("Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    primary.until_phase(Phase::Following);
    primary.until_cues(&cues);
    Pair { primary, backup, lan, dir }.end();
}

#[test]
fn a_pulled_cable_is_no_reason_to_stop() {
    let (pair, cues) = pair("cable");
    let (primary, backup) = (&pair.primary, &pair.backup);
    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    primary.act(Action::Go);
    primary.until_runs(cues[0], true);
    // Without a takeover it goes on with the primary.
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    backup.until_phase(Phase::Following);
    primary.act(Action::Go);
    backup.until_runs(cues[1], true);

    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    assert_eq!(primary.state().phase, Phase::Leading, "it cannot know");
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    primary.until_phase(Phase::Following);
    assert_eq!(backup.state().phase, Phase::Leading);
    // And back.
    std::thread::sleep(Duration::from_millis(50));
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    pair.follows(&cues);
    primary.until_phase(Phase::Leading);
    pair.end();
}

#[test]
fn a_restarted_primary_waits_for_what_runs() {
    let (pair, cues) = pair("restart");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    let primary = start(&lan, "primary", &folder);
    primary.until_phase(Phase::Leading);
    backup.until_state("asks", |state| state.question == Some(Question::PrimaryRestarted));
    backup.until_runs(cues[0], true);
    let plays_on = |state: &RedundancyState| {
        let lacks = state.peer.as_ref().and_then(|peer| peer.lacks.as_ref());
        lacks.is_some_and(|lacks| lacks.contains(&NotReady::PlaysOn))
    };
    primary.until_state("knows it", plays_on);
    let file = folder.join("Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(plays_on(&primary.state()), "it is not told again");
    backup.until_runs(cues[0], true);
    assert_eq!(backup.state().phase, Phase::OnItsOwn);
    backup.call(Call::Answer(Answer::Follow)).unwrap();
    backup.until_phase(Phase::Following);
    assert_eq!(backup.state().question, None);
    primary.act(Action::StartCue(cues[1]));
    backup.until_runs(cues[1], true);
    Pair { primary, backup, lan, dir }.end();
}

/// The primary crashed before it had saved, so its show is older than the backup's, and its user is asked. Also the cues that
/// were saved, and all.
fn older(name: &str) -> (Pair, Vec<CueId>, Vec<CueId>) {
    let (pair, mut cues) = pair(name);
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    let saved = cues.clone();
    cues.push(primary.add_wait());
    backup.until_cues(&cues);
    let folder = primary.crash();
    // (No autosave had been written yet, or there would be another question first.)
    let _ =
        std::fs::remove_file(ShowFile::load(&folder.join("Hamlet/Hamlet.jqshow")).unwrap().autosave_path());
    backup.until_phase(Phase::OnItsOwn);
    let primary = start(&lan, "primary", &folder);
    let file = folder.join("Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    primary.until_cues(&saved);
    primary.until_state("asks", |state| {
        matches!(&state.question, Some(Question::Version { mine, theirs, diverged: false })
            if theirs.changes > 0 && mine.changes == 0)
    });
    backup.until_state("waits", |state| state.lacks.contains(&NotReady::Question));
    backup.until_cues(&cues);
    (Pair { primary, backup, lan, dir }, saved, cues)
}

#[test]
fn an_older_show_never_replaces_a_newer_one_by_itself() {
    for answer in [Answer::Theirs, Answer::Mine] {
        let (Pair { primary, backup, lan, dir }, saved, cues) = older("older");

        primary.call(Call::Answer(answer)).unwrap();
        let chosen = if answer == Answer::Theirs { &cues } else { &saved };
        primary.until_cues(chosen);
        backup.until_phase(Phase::Following);
        backup.until_cues(chosen);
        // The other one is kept, on the computer that had it.
        let loser = if answer == Answer::Theirs { &primary } else { &backup };
        let path = loser.until_kept();
        let other = if answer == Answer::Theirs { &saved } else { &cues };
        assert_eq!(ids(&ShowFile::load(&path).unwrap().show), *other);
        // From here on it is one show again.
        primary.act(Action::StartCue(saved[0]));
        backup.until_runs(saved[0], true);
        Pair { primary, backup, lan, dir }.end();
    }
}

/// Taking over again goes on where the show is by then, not where this computer was as it was taken over from.
#[test]
fn control_taken_back_goes_on_where_the_other_one_was() {
    let (pair, mut cues) = pair("back-in-step");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::Following);
    backup.act(Action::StopCue(cues[0]));
    backup.act(Action::Go);
    backup.edits();
    cues.push(backup.add_wait());
    backup.act(Action::SetPlayhead(cues[2]));
    primary.until_cues(&cues);
    primary.until("the playhead", |told| told.state.run.playhead == Some(cues[2]));
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Following);
    assert_eq!(
        (primary.state().role, backup.state().role),
        (RedundancyRole::Primary, RedundancyRole::Backup)
    );
    assert_eq!((primary.state().question, primary.cues().len()), (None, 3));
    for computer in [primary, backup] {
        computer.until_runs(cues[0], false);
        computer.until_runs(cues[1], true);
    }
    primary.act(Action::Go);
    backup.until_runs(cues[2], true);
    pair.end();
}

/// A press that comes in on both, a little later on the one that is taken over from, does not take the lead back, though
/// that one is the backup by then.
#[test]
fn one_press_on_both_takes_over_once() {
    let (pair, _) = pair("one-press");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let press = |on: &Computer| {
        on.backend.send(Request::Osc(vec![("/takeOver".to_owned(), Vec::new())], Arc::new(()))).unwrap();
    };
    press(backup);
    primary.until_phase(Phase::Following);
    press(primary);
    primary.until_state("refused", |state| state.refused == 1);
    assert_eq!((primary.state().phase, backup.state().phase), (Phase::Following, Phase::Leading));
    pair.end();
}

/// The two led apart from each other; the version of the one that has to follow is chosen while a cue runs, which goes on.
#[test]
fn the_backups_version_can_be_taken_while_a_cue_runs() {
    let (pair, mut cues) = pair("taken-back");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::StartCue(cues[0]));
    backup.until_runs(cues[0], true);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::Following);
    pair.lan.network.stall(true);
    primary.until_phase(Phase::OnItsOwn);
    backup.edits();
    cues.push(backup.add_wait());
    // It has noted its version.
    std::thread::sleep(Duration::from_millis(1500));
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    primary.until_state("asks", |state| matches!(state.question, Some(Question::Version { .. })));
    primary.until_runs(cues[0], true);
    primary.call(Call::Answer(Answer::Theirs)).unwrap();
    primary.until_cues(&cues);
    primary.until_state("is answered", |state| state.question.is_none());
    primary.until_runs(cues[0], true);
    backup.until_phase(Phase::Following);
    backup.until_cues(&cues);
    backup.until_runs(cues[0], true);
    pair.end();
}

#[test]
fn a_show_edited_on_both_is_decided_by_the_user() {
    let (pair, cues) = pair("diverged");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    let mut mine = cues.clone();
    mine.push(primary.add_wait());
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.edits();
    let mut theirs = cues.clone();
    theirs.push(backup.add_wait());
    // Each has noted its version.
    std::thread::sleep(Duration::from_millis(1500));
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    // The primary is to follow, but what was edited there is not given up without a question.
    backup.until_state("asks", |state| {
        matches!(state.question, Some(Question::Version { diverged: true, .. }))
    });
    primary.until_phase(Phase::Preparing);
    primary.until_cues(&mine);
    backup.call(Call::Answer(Answer::Mine)).unwrap();
    primary.until_phase(Phase::Following);
    primary.until_cues(&theirs);
    primary.until("kept", |told| told.notices.iter().any(|n| matches!(n, Notice::VersionKept { .. })));
    pair.end();
}

#[test]
fn messages_go_out_once_and_what_was_missed_can_be_sent() {
    let (pair, cues) = pair("messages");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let desk = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    desk.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
    let came = || {
        let mut buffer = [0; 256];
        std::iter::from_fn(|| desk.recv(&mut buffer).ok()).count()
    };
    let device = NetDevice {
        id: "desk".into(),
        name: "Desk".into(),
        host: "127.0.0.1".into(),
        port: desk.local_addr().unwrap().port(),
        template: None,
    };
    primary.edit(EditOp::SetDevices { devices: vec![device] }).unwrap();
    primary.edit(EditOp::AddOsc { index: None, group: None }).unwrap();
    let mut cue = primary.cues().last().unwrap().clone();
    let CueKind::Osc(osc) = &mut cue.kind else { panic!() };
    osc.device = Some("desk".into());
    osc.messages = vec![OscMessage { address: "/light".into(), args: Vec::new() }];
    let id = cue.id;
    primary.edit(EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    primary.act(Action::StartCue(id));
    assert_eq!(came(), 1);
    backup.until_state("marked as held", |state| state.held == [id]);
    assert!(backup.state().unsent.is_empty(), "the primary was there");
    assert!(primary.state().held.is_empty());
    primary.act(Action::StartCue(cues[0]));
    backup.until_state("until the next step", |state| state.held.is_empty());

    // It hangs just as a cue that has begun is about to send.
    let mut late = primary.cues().last().unwrap().clone();
    late.pre_wait = 1.5;
    primary.edit(EditOp::UpdateCue { cue: Box::new(late) }).unwrap();
    primary.act(Action::StartCue(id));
    backup.until("it waits", |told| told.state.run.waiting.iter().any(|waiting| waiting.cue == id));
    primary.machine.power_off();
    std::thread::sleep(Duration::from_millis(1700));
    assert_eq!(came(), 1, "the primary's");
    backup.until_phase(Phase::OnItsOwn);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_state("one is listed", |state| state.unsent.len() == 1);
    let unsent = backup.state().unsent[0].clone();
    assert_eq!((unsent.cue, unsent.problem), (id, None));
    assert_eq!(came(), 0, "nothing by itself");
    backup.call(Call::SendUnsent(Some(unsent.id))).unwrap();
    assert_eq!(came(), 1);
    backup.until_state("sent", |state| state.unsent.is_empty());
    // It sends itself now.
    backup.act(Action::StartCue(id));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(came(), 1);
    pair.end();
}

#[test]
fn quitting_is_no_crash_and_the_backup_starts_with_what_it_had() {
    let (pair, cues) = pair("quit");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::FinishLink, PATIENCE).unwrap();
    backup.until_state("left", |state| state.link == LinkState::Lost(jq_link::Lost::Left));
    assert_eq!(backup.state().phase, Phase::OnItsOwn);
    let folder = backup.crash();
    let backup = start(&lan, "backup", &folder);
    // Before anything else, though the primary is not there.
    backup.until_cues(&cues);
    backup.until_phase(Phase::Preparing);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.act(Action::Go);
    backup.until_runs(cues[0], true);
    // The key is nowhere to be seen.
    let key = std::fs::read_to_string(folder.join("redundancy.json")).unwrap();
    let key: serde_json::Value = serde_json::from_str(&key).unwrap();
    let key = key["key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 64);
    assert!(!format!("{:?}", backup.state()).contains(&key));
    assert!(!std::fs::read_to_string(folder.join("settings.json")).unwrap().contains(&key));
    Pair { primary, backup, lan, dir }.end();
}

/// Changes lost in the primary's crash are offered there first; until that is decided no show is sent.
#[test]
fn a_recovered_autosave_is_the_show_the_backup_has() {
    let (pair, mut cues) = pair("autosave");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    cues.push(primary.add_wait());
    backup.until_cues(&cues);
    let path = ShowFile::load(&primary.dir.join("Hamlet/Hamlet.jqshow")).unwrap().autosave_path();
    let edited = Instant::now();
    while ShowFile::load(&path).map_or(0, |autosave| autosave.show.cues.len()) < cues.len() {
        assert!(edited.elapsed() < PATIENCE, "no autosave");
        std::thread::sleep(Duration::from_millis(20));
    }
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    let primary = start(&lan, "primary", &folder);
    let file = folder.join("Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    backup.until_state("undecided", |state| state.lacks.contains(&NotReady::Undecided));
    backup.until_cues(&cues);
    primary.backend.ask_blocking(|reply| Request::Recover(true, reply), PATIENCE).unwrap();
    backup.until_phase(Phase::Following);
    backup.until_cues(&cues);
    assert_eq!((primary.state().question, primary.cues().len()), (None, 3));
    assert!(!backup.has_notice(|notice| matches!(notice, Notice::VersionKept { .. })));
    Pair { primary, backup, lan, dir }.end();
}

/// What the backup has is a show of the program's own until it is saved as another one, which has all it needs.
#[test]
fn a_show_taken_over_can_be_saved_as_a_complete_one() {
    let (pair, _) = pair("save-as");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let sound = pair.dir.join("silence.wav");
    let mut wav = remote::render::wav_header(4800).to_vec();
    wav.resize(wav.len() + 4800 * 4, 0);
    std::fs::write(&sound, wav).unwrap();
    let import = crate::session::Import { copy_outside: true, ..Default::default() };
    primary.edit(EditOp::AddSounds { paths: vec![sound], index: None, import, group: None }).unwrap();
    primary.until("copied", |told| {
        told.state.imports.is_empty() && told.view.as_ref().is_some_and(|view| view.show.cues.len() == 3)
    });
    backup.until_cues(&primary.cues().iter().map(|cue| cue.id).collect::<Vec<_>>());
    let own = backup.dir.join("own");
    std::fs::create_dir_all(&own).unwrap();
    backup.until_state("asks for a folder", |state| state.lacks.contains(&NotReady::Folder));
    backup.call(Call::CopyAll(own.clone())).unwrap();
    backup.until_state("the file is here", |state| state.lacks == [NotReady::NoAudio]);
    let options = jq_core::SaveAsOptions::default();
    let refused = crate::save_as::save_as(&backup.backend, &own, "Mine", options);
    assert_eq!(refused, Err(AppError::IsBackup.into()));
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::Following);
    backup.edits();
    crate::save_as::save_as(&backup.backend, &own, "Mine", options).unwrap();
    let saved = ShowFile::load(&own.join("Mine/Mine.jqshow")).unwrap();
    let CueKind::Sound(sound) = &saved.show.cues[2].kind else { panic!() };
    assert!(saved.media_dir().starts_with(&own) && saved.media_dir().join(&sound.file).exists());
    backup.until("goes on there", |told| told.view.as_ref().is_some_and(|view| view.path == saved.path));
    backup.writer.flush_all();
    let settings = LocalSettings::load_general(&backup.dir.join("settings.json")).unwrap();
    assert_eq!(settings.last_show, Some(saved.path));
    pair.end();
}

/// Nobody can tell any more whether the button is still held, so the cue does what it does when it is let go.
#[test]
fn a_takeover_lets_go_of_held_cues() {
    let (pair, cues) = pair("held");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let mut held = primary.cues()[0].clone();
    (held.release_trigger, held.second_trigger) = (true, jq_show::SecondTrigger::Stop);
    primary.edit(EditOp::UpdateCue { cue: Box::new(held) }).unwrap();
    primary.act(Action::StartCue(cues[0]));
    primary.act(Action::StartCue(cues[1]));
    backup.until_runs(cues[0], true);
    backup.until_runs(cues[1], true);
    backup.call(Call::TakeOver { by_control: true }).unwrap();
    for computer in [primary, backup] {
        computer.until_runs(cues[0], false);
        computer.until_runs(cues[1], true);
    }
    pair.end();
}

/// A GO after a takeover must not start the show from the top.
#[test]
fn a_backup_that_joins_after_the_last_cue_stands_there_too() {
    let (pair, cues) = pair("end");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::Go);
    primary.act(Action::Go);
    backup.until("the end", |told| told.state.run.playhead.is_none());
    primary.act(Action::StopAll);
    // It follows anew, with a session of its own.
    pair.lan.network.cut();
    let folder = pair.backup.dir.clone();
    backup.until_phase(Phase::OnItsOwn);
    backup.machine.crash();
    backup.writer.flush_all();
    pair.lan.network.rejoin();
    let again = start(&pair.lan, "backup", &folder);
    again.until_phase(Phase::Following);
    again.until("the end again", |told| told.state.run.playhead.is_none());
    again.call(Call::TakeOver { by_control: false }).unwrap();
    again.act(Action::Go);
    std::thread::sleep(Duration::from_millis(200));
    assert!(again.told.lock().unwrap().state.run.fading.is_empty());
    primary.until_phase(Phase::Following);
    again.act(Action::StartCue(cues[0]));
    again.until_runs(cues[0], true);
    again.machine.crash();
    again.writer.flush_all();
    pair.end();
}

#[test]
fn a_new_name_goes_over_the_link_there_is() {
    let (pair, cues) = pair("rename");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    let named = |of: &Computer, name: &str| of.state().peer.as_ref().is_some_and(|peer| peer.name == name);
    for (renamed, other) in [(primary, backup), (backup, primary)] {
        renamed.call(Call::Rename(Some("  FOH-9\n".into()))).unwrap();
        let start = Instant::now();
        while !named(other, "FOH-9") {
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..200 {
            assert_eq!(
                (&primary.state().link, backup.state().phase),
                (&LinkState::Connected, Phase::Following)
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(renamed.state().name, "FOH-9");
    }
    // Also for the connections to come.
    pair.lan.network.cut();
    pair.lan.network.rejoin();
    backup.until_phase(Phase::Following);
    assert!(named(primary, "FOH-9") && named(backup, "FOH-9"));
    pair.end();
}

/// They wait for each other for ever, which is said; who leads stays with the user.
#[test]
fn two_primaries_are_told_from_a_backup_that_is_off() {
    let (pair, _) = pair("twins");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let machine =
        known::KnownFile::read(backup.dir.join("redundancy.json"), backup.writer.clone()).known.machine;
    let answers = |machine: &str| Found {
        address: std::net::Ipv4Addr::LOCALHOST,
        port: 1,
        machine: machine.into(),
        name: "FOH-2".into(),
        version: String::new(),
    };
    primary.pretend(|pretended| pretended.found = vec![answers("another"), answers(&machine)]);
    backup.become_role(RedundancyRole::Primary);
    primary.until_state("told", |state| state.also_primary.as_deref() == Some("FOH-2"));
    assert_eq!((primary.state().phase, backup.state().phase), (Phase::Leading, Phase::Leading));
    assert_eq!(backup.state().also_primary, None, "it has not been answered");
    backup.become_role(RedundancyRole::Backup);
    backup.until_phase(Phase::Following);
    primary.until_state("no more", |state| state.also_primary.is_none());
    pair.end();
}

#[test]
fn a_port_that_is_taken_is_no_matter_once_it_is_not_wanted() {
    let (pair, _) = pair("port");
    let dir = pair.dir.join("second");
    // Another program on the primary's computer.
    let second = start(&pair.lan, "primary", &dir);
    second.become_role(RedundancyRole::Primary);
    second.until_state("told", |state| matches!(state.link, LinkState::NotListening(_)));
    assert!(second.has_notice(|notice| matches!(notice, Notice::RedundancyListenFailed { .. })));
    second
        .call(Call::Set(RedundancySettings { role: RedundancyRole::Backup, ..Default::default() }))
        .unwrap();
    second.until_state("no address", |state| state.link == LinkState::Off);
    second.become_role(RedundancyRole::Standalone);
    second.writer.flush_all();
    pair.end();
}

/// A computer still applied as the primary answers its own search: it is not offered to itself.
#[test]
fn a_search_does_not_find_this_computer() {
    let found = |machine: &str| Found {
        address: std::net::Ipv4Addr::LOCALHOST,
        port: 47_650,
        machine: machine.into(),
        name: machine.into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let machines = super::others(vec![found("own"), found("other")], "own");
    assert_eq!(machines.iter().map(|found| found.machine.as_str()).collect::<Vec<_>>(), ["other"]);
}
