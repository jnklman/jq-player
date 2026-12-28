//! The pilot tones of two computers whose outputs and inputs are wired to each other: what comes out of the real callback of
//! one gets to the captures of the other, only without devices.

use std::collections::VecDeque;

use jq_core::{InputStatus, PilotTone, ToneInput};

use super::*;
use crate::session::tests::sinks;

const RATE: usize = 48_000;
const CHANNELS: usize = 4;
/// The tone's.
const CHANNEL: usize = 4;
/// Both computers hear the tone, and each knows that the other one sends it.
const KNOWN: Duration = Duration::from_millis(3_500);
const LONG: Duration = Duration::from_millis(4_500);

/// A cable from the tone's channel of an output to an input whose device never stops: without anything at the other end
/// there is noise on it.
#[derive(Clone, Default)]
struct Cable {
    samples: Arc<Mutex<VecDeque<f32>>>,
    cut: Arc<AtomicBool>,
}

impl Cable {
    /// How much is on its way, as the two do not run evenly.
    const HELD: usize = RATE / 10;

    fn put(&self, frames: &[f32], channels: usize) {
        if self.cut.load(Ordering::Relaxed) {
            return;
        }
        let mut samples = self.samples.lock().unwrap();
        samples.extend(frames.chunks_exact(channels).map(|f| f.get(CHANNEL - 1).copied().unwrap_or(0.0)));
        let beyond = samples.len().saturating_sub(4 * Self::HELD);
        samples.drain(..beyond);
    }

    /// Feeds `inputs`, on their second channel, until the cable goes.
    fn into(self, inputs: FakeInputs, over: Arc<AtomicBool>) -> JoinHandle<()> {
        const BLOCK: usize = RATE / 100;
        std::thread::spawn(move || {
            let (mut next, mut flows, mut noise) = (Instant::now(), false, 1u32);
            while !over.load(Ordering::Relaxed) {
                let mut samples = self.samples.lock().unwrap();
                flows = samples.len() >= if flows { BLOCK } else { Self::HELD };
                let mut frames = Vec::with_capacity(2 * BLOCK);
                for _ in 0..BLOCK {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let hiss = (noise >> 16) as f32 / 65_536.0 * 2e-5 - 1e-5;
                    let sample = if flows { samples.pop_front().unwrap_or(0.0) } else { 0.0 };
                    frames.extend([hiss, sample + hiss]);
                }
                drop(samples);
                inputs.feed(&frames, 2);
                next += Duration::from_millis(10);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        })
    }
}

struct Wired {
    pair: Pair,
    cues: Vec<CueId>,
    /// From the primary to the backup, and back.
    there: Cable,
    back: Cable,
    over: Arc<AtomicBool>,
    cables: Vec<JoinHandle<()>>,
}

fn tone(device: &str) -> PilotTone {
    let input = ToneInput { host: None, device: Some(device.into()), channel: 2 };
    PilotTone { on: true, channel: Some(CHANNEL), input: Some(input), ..PilotTone::default() }
}

impl Computer {
    fn set_tone(&self, tone: PilotTone) {
        self.until("its settings", |told| {
            told.view.as_ref().is_some_and(|view| view.settings.redundancy.role == told.state.redundancy.role)
        });
        let settings = RedundancySettings { tone, ..self.settings().redundancy };
        self.call(Call::Set(settings)).unwrap();
    }

    #[track_caller]
    fn until_sends(&self, sends: Sends) {
        self.until_state(&format!("{sends:?}"), |state| {
            state.pilot.as_ref().is_some_and(|p| p.sends == sends)
        });
    }

    #[track_caller]
    fn until_hears(&self, hears: Hears) {
        self.until_state(&format!("{hears:?}"), |state| self::hears(state) == Some(hears));
    }

    /// For some seconds it asks nothing and does not take over.
    #[track_caller]
    fn is_calm(&self) {
        let start = Instant::now();
        while start.elapsed() < LONG {
            let state = self.state();
            assert_eq!((state.trouble, state.phase.leads()), (None, false), "{:?}", state.pilot);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn hears(state: &RedundancyState) -> Option<Hears> {
    Some(state.pilot.as_ref()?.listens.as_ref()?.hears)
}

/// Two that hear each other's tone.
fn wired(name: &str) -> Wired {
    let (there, back) = (Cable::default(), Cable::default());
    let sink = |which: &str| format!("@{which}-of-{name}");
    let (to_backup, to_primary) = (there.clone(), back.clone());
    sinks::plug_in(&sink("primary"), CHANNELS as u16, move |samples, count| to_backup.put(samples, count));
    sinks::plug_in(&sink("backup"), CHANNELS as u16, move |samples, count| to_primary.put(samples, count));
    let dir = tempdir(&format!("redundancy-{name}"));
    for which in ["primary", "backup"] {
        let dir = dir.join(which);
        std::fs::create_dir_all(&dir).unwrap();
        let settings = format!(r#"{{"device": "{}", "go_lockout": 0.0, "language": "en"}}"#, sink(which));
        std::fs::write(dir.join("settings.json"), settings).unwrap();
    }
    let (pair, cues) = pair_in(dir);
    let over = Arc::new(AtomicBool::new(false));
    let cables = vec![
        there.clone().into(pair.backup.inputs.clone(), over.clone()),
        back.clone().into(pair.primary.inputs.clone(), over.clone()),
    ];
    for computer in [&pair.primary, &pair.backup] {
        computer.set_tone(tone("desk"));
    }
    let wired = Wired { pair, cues, there, back, over, cables };
    wired.hear_each_other();
    wired
}

impl Wired {
    #[track_caller]
    fn hear_each_other(&self) {
        for computer in [&self.pair.primary, &self.pair.backup] {
            computer.until_sends(Sends::On);
            computer.until_hears(Hears::Other);
        }
        std::thread::sleep(KNOWN);
    }

    fn end(self) {
        self.over.store(true, Ordering::Relaxed);
        self.cables.into_iter().for_each(|cable| cable.join().unwrap());
        self.pair.end();
    }
}

#[test]
fn one_press_on_take_over_switches_the_sound_as_well() {
    let wired = wired("tone-takeover");
    let (primary, backup) = (&wired.pair.primary, &wired.pair.backup);
    for computer in [primary, backup] {
        let state = computer.state();
        assert_eq!(state.tone, Tone::Heard);
        let pilot = state.pilot.clone().unwrap();
        assert!(pilot.crossed.is_empty());
        let listens = pilot.listens.unwrap();
        assert_eq!((listens.input.status, listens.level_db), (InputStatus::Running, Some(-20)));
    }
    primary.act(Action::Go);
    backup.until_runs(wired.cues[0], true);

    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_taken_over();
    // What was the primary's falls silent, and a unit that looks for it goes over to this one, which has never stopped.
    primary.until_sends(Sends::Off(Silence::StoodDown));
    backup.until_hears(Hears::Stopped);
    assert_eq!(backup.state().tone, Tone::Unknown);
    primary.until_hears(Hears::Other);
    assert_eq!(hears(&primary.state()), Some(Hears::Other));

    // As the backup of the one that leads now it has one again.
    primary.call(Call::Join).unwrap();
    primary.until_phase(Phase::Following);
    primary.until_sends(Sends::On);
    wired.hear_each_other();
    assert_eq!(
        (primary.state().role, backup.state().role),
        (RedundancyRole::Backup, RedundancyRole::Primary)
    );
    // Each has the tone it had, or a changeover unit would have to be set anew.
    for (cable, tone) in [(&wired.there, jq_audio::PRIMARY_TONE), (&wired.back, jq_audio::BACKUP_TONE)] {
        let frequency = cable.frequency();
        assert!((frequency - tone).abs() < 60.0, "{frequency} Hz in place of {tone}");
    }
    // The user says anew which is which.
    let settings = RedundancySettings { role: RedundancyRole::Standalone, ..backup.settings().redundancy };
    backup.call(Call::Set(settings)).unwrap();
    backup.become_role(RedundancyRole::Primary);
    for computer in [primary, backup] {
        computer.until_state("its own tone", |state| !state.tones_swapped);
    }
    wired.end();
}

impl Computer {
    #[track_caller]
    fn until_taken_over(&self) {
        self.until_state("took over", |state| state.phase == Phase::Leading && state.taken.is_some());
    }
}

/// Another device, no show, the tone switched off: the primary says that it sends none.
#[test]
fn a_tone_that_stops_for_a_reason_is_no_failure() {
    let wired = wired("tone-meant");
    let (primary, backup) = (&wired.pair.primary, &wired.pair.backup);
    backup.mode(TakeoverMode::Automatic);

    let cable = wired.there.clone();
    let slow = "@other-of-tone-meant";
    sinks::plug_in(slow, CHANNELS as u16, move |samples, count| cable.put(samples, count));
    sinks::slow_down(slow, Duration::from_millis(4_000));
    primary.set(|settings| settings.device = Some(slow.into()));
    // (Set is answered once it is open.)
    primary.until_sends(Sends::On);
    backup.until_hears(Hears::Other);
    backup.is_calm();

    primary.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    primary.until_sends(Sends::Off(Silence::NoShow));
    backup.is_calm();
    primary.new_show("Lear");
    let cue = primary.add_wait();
    backup.until_cues(&[cue]);
    wired.hear_each_other();

    let off = PilotTone { on: false, ..tone("desk") };
    primary.set_tone(off);
    primary.until_state("off", |state| state.pilot.is_none());
    backup.until_hears(Hears::Stopped);
    backup.is_calm();
    // Not even if the network is gone then: nothing says that the primary is, only the line.
    wired.pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    let start = Instant::now();
    while start.elapsed() < LONG {
        assert!(!backup.state().phase.leads());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(backup.state().trouble.map(|trouble| trouble.failure), Some(Failure::Silent));
    wired.end();
}

#[test]
fn a_cut_network_is_told_from_a_dead_primary() {
    let wired = wired("tone-dead");
    let (primary, backup) = (&wired.pair.primary, &wired.pair.backup);
    backup.mode(TakeoverMode::Automatic);
    wired.pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    backup.is_calm();
    assert_eq!(backup.state().tone, Tone::Heard);
    wired.pair.lan.network.stall(false);
    wired.pair.lan.network.rejoin();
    backup.until_phase(Phase::Following);
    std::thread::sleep(Duration::from_millis(500));

    // Without power: nothing on the network, nothing on the cable.
    primary.machine.power_off();
    wired.there.cut.store(true, Ordering::Relaxed);
    backup.until_state("took over", |state| {
        state.taken.is_some_and(|taken| taken.by == TakenBy::Itself(Failure::Dead))
    });
    assert_eq!(backup.state().pilot.as_ref().unwrap().sends, Sends::On);
    wired.end();
}

/// The cable between the two falls out while all goes on: worth a question, but no reason to take over.
#[test]
fn a_tone_that_is_gone_with_the_link_there_is_asked_about() {
    let wired = wired("tone-gone");
    let backup = &wired.pair.backup;
    backup.mode(TakeoverMode::Automatic);
    wired.there.cut.store(true, Ordering::Relaxed);
    wired.back.cut.store(true, Ordering::Relaxed);
    backup.until_state("asks", |state| {
        state.trouble.is_some_and(|trouble| trouble.failure == Failure::ToneGone && trouble.asks)
    });
    // The primary sees it as well, of the backup.
    wired.pair.primary.until_hears(Hears::Gone);
    let start = Instant::now();
    while start.elapsed() < LONG {
        assert!(!backup.state().phase.leads());
        std::thread::sleep(Duration::from_millis(5));
    }
    wired.there.cut.store(false, Ordering::Relaxed);
    backup.until_state("well again", |state| state.trouble.is_none());
    wired.end();
}

/// The show thread stands still, but its audio plays on: the tone stops all the same, and is back a while after it.
#[test]
fn the_tone_stops_while_the_show_thread_hangs() {
    let wired = wired("tone-hangs");
    let (primary, backup) = (&wired.pair.primary, &wired.pair.backup);
    // (It stands as soon as it has something to tell.)
    let hang = |place: usize| {
        let held = primary.told.lock().unwrap();
        primary.act(Action::SetPlayhead(wired.cues[place]));
        held
    };
    let short = hang(1);
    std::thread::sleep(Duration::from_millis(1_200));
    drop(short);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1_500) {
        assert_eq!(hears(&backup.state()), Some(Hears::Other), "a hold-up is no hang");
        std::thread::sleep(Duration::from_millis(5));
    }
    let hangs = hang(0);
    backup.until_hears(Hears::Gone);
    backup.until_state("asks", |state| state.trouble.is_some_and(|trouble| trouble.asks));
    drop(hangs);
    primary.until_sends(Sends::Off(Silence::Hung));
    primary.until_sends(Sends::On);
    backup.until_hears(Hears::Other);
    backup.until_state("well again", |state| state.trouble.is_none());
    std::thread::sleep(KNOWN);

    // Taken over from meanwhile, it stays silent: not a sample of its tone comes out.
    let hangs = hang(1);
    backup.until_hears(Hears::Gone);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_taken_over();
    let sounded = wired.there.listen_for_tone();
    drop(hangs);
    primary.until_sends(Sends::Off(Silence::StoodDown));
    std::thread::sleep(Duration::from_millis(1_500));
    assert!(!sounded.load(Ordering::Relaxed));
    wired.end();
}

impl Cable {
    /// Of what is on it, by the zero crossings.
    fn frequency(&self) -> f64 {
        let samples: Vec<f32> = self.samples.lock().unwrap().iter().copied().collect();
        let crossings = samples.windows(2).filter(|two| two[0] < 0.0 && two[1] >= 0.0).count();
        crossings as f64 * RATE as f64 / samples.len() as f64
    }

    /// Whether anything but silence is put in from now on. (The feeding end takes it all the same.)
    fn listen_for_tone(&self) -> Arc<AtomicBool> {
        let (sounded, cable) = (Arc::new(AtomicBool::new(false)), self.clone());
        let tell = sounded.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(8) {
                // (0.001: far below the tone, far above the keep-alive noise.)
                if cable.samples.lock().unwrap().iter().any(|sample| sample.abs() > 0.001) {
                    tell.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        sounded
    }
}

/// Wired to itself a computer knows nothing of the other one, however well it hears.
#[test]
fn its_own_tone_is_not_taken_for_the_other_ones() {
    let wired = wired("tone-itself");
    let backup = &wired.pair.backup;
    wired.there.cut.store(true, Ordering::Relaxed);
    let loops = Cable { samples: wired.there.samples.clone(), cut: Arc::default() };
    let device = "@itself-of-tone-itself";
    sinks::plug_in(device, CHANNELS as u16, move |samples, count| loops.put(samples, count));
    backup.set(|settings| settings.device = Some(device.into()));
    backup.until_hears(Hears::Itself);
    let state = backup.state();
    assert_eq!((state.tone, state.trouble), (Tone::Unknown, None));
    wired.end();
}

/// A primary started anew does not take the sound from the backup that plays on.
#[test]
fn a_primary_started_anew_is_silent_while_the_backup_plays_on() {
    let Wired { pair, cues, there, over, cables, .. } = wired("tone-anew");
    let Pair { primary, backup, lan, dir } = pair;
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    // (Its threads may outlive it here, but nothing of them is to be heard.)
    there.cut.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(50));
    there.samples.lock().unwrap().clear();
    let there = Cable { samples: there.samples.clone(), cut: Arc::default() };
    let sounded = there.listen_for_tone();
    let plays = there.clone();
    sinks::plug_in("@primary-of-tone-anew", CHANNELS as u16, move |samples, count| plays.put(samples, count));
    let folder = primary.crash();
    let file = folder.join("Hamlet/Hamlet.jqshow");
    backup.until_phase(Phase::OnItsOwn);
    let primary = start(&lan, "primary", &folder);
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    primary.until_sends(Sends::Off(Silence::BackupPlaysOn));
    std::thread::sleep(Duration::from_secs(3));
    assert!(!sounded.load(Ordering::Relaxed));
    backup.until_runs(cues[0], true);
    assert_eq!(backup.state().question, Some(Question::PrimaryRestarted));
    backup.call(Call::Answer(Answer::Follow)).unwrap();
    primary.until_sends(Sends::On);
    backup.until_hears(Hears::Other);
    over.store(true, Ordering::Relaxed);
    cables.into_iter().for_each(|cable| cable.join().unwrap());
    Pair { primary, backup, lan, dir }.end();
}

/// What is set but cannot be is said, and what is routed onto the channel.
#[test]
fn the_state_says_why_there_is_no_tone() {
    let (pair, _) = pair("tone-why");
    let primary = &pair.primary;
    assert!(primary.state().pilot.is_none());
    primary.set_tone(PilotTone { channel: None, input: None, ..tone("desk") });
    primary.until_sends(Sends::Off(Silence::NoChannelSet));
    primary.set_tone(PilotTone { channel: Some(2), input: None, ..tone("desk") });
    // (The outputs of the test are silent ones.)
    primary.until_sends(Sends::Off(Silence::NoDevice));
    let pilot = primary.state().pilot.clone().unwrap();
    assert_eq!((pilot.crossed.len(), pilot.listens), (2, None));
    assert_eq!(pilot.crossed[1], Crossed::Preview);

    sinks::plug_in("@why", 2, |_, _| {});
    primary.set(|settings| settings.device = Some("@why".into()));
    primary.until_sends(Sends::On);
    primary.set_tone(PilotTone { channel: Some(7), ..tone("desk") });
    primary.until_sends(Sends::Off(Silence::NoChannel { channels: 2 }));
    primary.until_state("nothing crosses", |state| state.pilot.as_ref().unwrap().crossed.is_empty());
    primary.until_state("listens", |state| {
        let listens = state.pilot.as_ref().unwrap().listens.as_ref();
        listens.is_some_and(|listens| {
            listens.hears == Hears::Nothing && listens.input.status == InputStatus::Opening
        })
    });
    let nowhere = RedundancySettings {
        tone: PilotTone { channel: Some(0), ..tone("desk") },
        ..primary.settings().redundancy
    };
    assert_eq!(primary.call(Call::Set(nowhere)), Err(AppError::ChannelsFromOne.into()));
    primary.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    primary.until_sends(Sends::Off(Silence::NoShow));
    pair.end();
}
