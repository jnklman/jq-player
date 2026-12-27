//! Anything the operators and the network can do, in any order. Never may both lead while they hear each other, or one take
//! over by itself, as nothing fails but the network; and left alone the two have to come to the same show and play the same.

use std::sync::atomic::AtomicU32;

use super::joining::same;
use super::media::{sound, wav, write_show};
use super::*;

/// For so long both may think that they lead, or be seen so, once they are connected.
const SETTLES: Duration = Duration::from_millis(1500);

fn dead(computer: &Computer) -> bool {
    !matches!(computer.state().link, LinkState::Connected)
}

/// What is done to one of the two.
fn operate(computer: &Computer, random: &mut fastrand::Rng, added: &mut u32) {
    let cues: Vec<CueId> = match computer.told.lock().unwrap().view.as_ref() {
        Some(view) => view.show.cues.iter().map(|cue| cue.id).collect(),
        None => return,
    };
    let Some(cue) = random.choice(&cues).copied() else { return };
    let action = [
        Action::Go,
        Action::Go,
        Action::Go,
        Action::StartCue(cue),
        Action::StartCue(cue),
        Action::StopCue(cue),
        Action::FadeCue(cue),
        Action::TogglePauseCue(cue),
        Action::PauseAll,
        Action::ResumeAll,
        Action::JumpForward(cue),
        Action::VolumeDown(cue),
        Action::VolumeUp(cue),
        Action::ExitLoopCue(cue),
        Action::SetPlayhead(cue),
        Action::Oops,
        Action::StopAll,
    ];
    match random.u32(..10) {
        0 => {
            // (What is refused, as this one does not lead, is refused.)
            if computer.edit(EditOp::AddWait { index: Some(0), group: None }).is_ok() {
                *added += 1;
            }
        }
        1 => drop(computer.edit(EditOp::Undo)),
        2 if cues.len() > 4 => drop(computer.edit(EditOp::Delete { ids: vec![cue] })),
        _ => computer.act(*random.choice(&action).unwrap()),
    }
}

fn anything(name: &str, seed: u64, turns: usize) {
    let mut random = fastrand::Rng::with_seed(seed);
    let dir = tempdir(&format!("redundancy-{name}-{seed}"));
    let lan = Lan::new();
    let media: Vec<(String, Vec<u8>)> = [0.7, 2.0, 9.0, 40.0]
        .iter()
        .enumerate()
        .map(|(i, secs)| (format!("{i}.wav"), wav(*secs, 0)))
        .collect();
    let media: Vec<(&str, Vec<u8>)> = media.iter().map(|(name, wav)| (name.as_str(), wav.clone())).collect();
    let path = write_show(&dir.join("primary/show"), &media);
    // Loops and follow-ons go on by themselves on both.
    let mut file = ShowFile::load(&path).unwrap();
    let mut looped = sound("1.wav");
    let CueKind::Sound(kind) = &mut looped.kind else { panic!() };
    kind.loop_mode = jq_show::Repeat::Forever;
    file.show.cues.push(looped);
    file.show.cues[0].follow = jq_show::Follow::new(jq_show::FollowWhen::End);
    file.save().unwrap();
    let one = start(&lan, "primary", &dir.join("primary"));
    let other = start(&lan, "backup", &dir.join("backup"));
    one.backend.ask_blocking(|reply| Request::Open(path, reply), PATIENCE).unwrap();
    one.edits();
    one.become_role(RedundancyRole::Primary);
    other.become_role(RedundancyRole::Backup);
    other.until_state("not paired", |state| state.lacks.contains(&NotReady::NotPaired));
    one.call(Call::ShowCode(true)).unwrap();
    one.until_state("a code", |state| state.pairing_code.is_some());
    other.call(Call::Pair(one.state().pairing_code.clone().unwrap())).unwrap();
    other.until_phase(Phase::Following);
    other.copy_all();
    other.until_ready();

    [&one, &other].into_iter().for_each(|computer| computer.mode(TakeoverMode::Automatic));

    let itself = AtomicBool::new(false);
    let (over, longest) = (AtomicBool::new(false), AtomicU32::new(0));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut both = None;
            while !over.load(Ordering::Relaxed) {
                let lead = [&one, &other]
                    .iter()
                    .all(|computer| computer.state().phase == Phase::Leading && !dead(computer));
                match lead {
                    true => {
                        let lasts = both.get_or_insert_with(Instant::now).elapsed();
                        longest.fetch_max(lasts.as_millis() as u32, Ordering::Relaxed);
                    }
                    false => both = None,
                }
                let by_itself = |computer: &&Computer| {
                    computer.state().taken.is_some_and(|taken| matches!(taken.by, TakenBy::Itself(_)))
                };
                itself.fetch_or([&one, &other].iter().any(by_itself), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        // (A test that fails has to end as well.)
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut added = 0;
            for _ in 0..turns {
                let computer = if random.u32(..8) == 0 { &other } else { &one };
                let leader = [&one, &other].into_iter().find(|computer| computer.state().phase.leads());
                match random.u32(..60) {
                    0 | 1 => lan.network.cut(),
                    2 | 3 => lan.network.stall(true),
                    4..=11 => lan.network.rejoin(),
                    12..=14 => {
                        let ms = |random: &mut fastrand::Rng| Duration::from_millis(random.u64(..60));
                        lan.network.set_delay(ms(&mut random), ms(&mut random));
                    }
                    15 | 16 => drop(computer.call(Call::TakeOver { by_control: random.bool() })),
                    17 => drop(other.call(Call::TakeOver { by_control: false })),
                    18..=21 => {
                        drop(one.call(Call::Join));
                        drop(other.call(Call::Join));
                    }
                    22 => {
                        let answer = if random.bool() { Answer::Mine } else { Answer::Theirs };
                        drop(computer.call(Call::Answer(answer)));
                    }
                    23 => {
                        // Its show thread stands still for a moment, with something to do behind it.
                        let held = computer.told.lock().unwrap();
                        computer.act(Action::Go);
                        std::thread::sleep(Duration::from_millis(random.u64(..700)));
                        computer.act(Action::Go);
                        drop(held);
                    }
                    24 => leader.into_iter().for_each(Computer::edits_if_it_may),
                    _ => operate(leader.unwrap_or(computer), &mut random, &mut added),
                }
                std::thread::sleep(Duration::from_millis(random.u64(..90)));
            }
            lan.network.set_delay(Duration::from_millis(1), Duration::ZERO);
            lan.network.stall(false);
            lan.network.rejoin();
            let settled = Instant::now();
            // The users settle what is left to them.
            let (leader, backup) = loop {
                let phases = [one.state().phase, other.state().phase];
                match phases {
                    [Phase::Leading, Phase::Following] => break (&one, &other),
                    [Phase::Following, Phase::Leading] => break (&other, &one),
                    _ => {}
                }
                for computer in [&one, &other] {
                    let state = computer.state();
                    if state.phase == Phase::StoodDown {
                        drop(computer.call(Call::Join));
                    }
                    if matches!(state.question, Some(Question::Version { .. })) {
                        drop(computer.call(Call::Answer(Answer::Theirs)));
                    }
                }
                assert!(
                    settled.elapsed() < PATIENCE,
                    "{seed}: nothing is settled: {:#?}\n{:#?}",
                    one.state(),
                    other.state()
                );
                std::thread::sleep(Duration::from_millis(50));
            };
            same(leader, backup);
            // The commands go on where they were.
            leader.act(Action::StopAll);
            let cue = leader.cues().last().unwrap().id;
            leader.act(Action::StartCue(cue));
            let runs = |told: &Told| {
                let run = &told.state.run;
                run.active.iter().any(|is| is.cue == cue) || run.fading.iter().any(|is| is.cue == cue)
            };
            leader.until("one more", runs);
            backup.until("one more there", runs);
        }));
        over.store(true, Ordering::Relaxed);
        if let Err(e) = done {
            eprintln!("seed {seed}");
            std::panic::resume_unwind(e);
        }
    });
    assert!(!itself.load(Ordering::Relaxed), "{seed}: one took over by itself");
    let longest = Duration::from_millis(longest.load(Ordering::Relaxed).into());
    assert!(longest < SETTLES, "{seed}: both led for {longest:?}");
    // The show threads go on; without a show they keep nothing.
    for computer in [&one, &other] {
        computer.become_role(RedundancyRole::Standalone);
        computer.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    }
    Pair { primary: one, backup: other, lan, dir }.end();
}

impl Computer {
    /// Leaves show mode, if it leads.
    fn edits_if_it_may(&self) {
        let _ = self.backend.ask_blocking(|reply| Request::SetShowMode(false, reply), PATIENCE);
    }
}

#[test]
fn whatever_happens_the_two_come_to_the_same() {
    std::thread::scope(|scope| {
        for seed in 0..4 {
            scope.spawn(move || anything("anything", seed, 120));
        }
    });
}

/// Run it after larger changes. `JQ_SEED`: where to begin.
#[test]
#[ignore = "takes minutes"]
fn whatever_happens_for_long_the_two_come_to_the_same() {
    let first: u64 = std::env::var("JQ_SEED").ok().and_then(|seed| seed.parse().ok()).unwrap_or(100);
    for round in 0..25 {
        std::thread::scope(|scope| {
            for i in 0..8 {
                scope.spawn(move || anything("long", first + round * 8 + i, 400));
            }
        });
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        println!("{round}: {:?}", status.lines().find(|line| line.starts_with("VmRSS")));
    }
}
