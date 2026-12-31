//! Joining and coming back while cues run, and that the two stay the same.

use jq_core::ActiveState;

use super::media::{wav, with_media};
use super::*;
use crate::redundancy::limits::Able;

/// How many reports in a row have to find nothing.
const ALIKE: usize = 4;
/// So near to its beginning or its end (seconds) a cue may play on one of the two only.
const TURNS: f64 = 0.2;

/// A pair with these files (seconds of silence) in place on both.
fn with_sounds(name: &str, seconds: &[f64]) -> (Pair, Vec<CueId>) {
    let files: Vec<(String, Vec<u8>)> =
        seconds.iter().enumerate().map(|(i, secs)| (format!("{i}.wav"), wav(*secs, i as u8))).collect();
    let media: Vec<(&str, Vec<u8>)> = files.iter().map(|(name, wav)| (name.as_str(), wav.clone())).collect();
    let pair = with_media(name, &media);
    pair.backup.copy_all();
    pair.backup.until_ready();
    let cues = pair.primary.cues().iter().map(|cue| cue.id).collect();
    (pair, cues)
}

/// What a computer plays, with where that is in seconds.
fn plays(computer: &Computer) -> Vec<(CueId, f64)> {
    let told = computer.told.lock().unwrap();
    told.state.run.active.iter().map(|active| (active.cue, active.elapsed)).collect()
}

impl Computer {
    /// As the backup: the reports from now on find nothing that differs, `ALIKE` of them in a row.
    #[track_caller]
    pub(super) fn until_alike(&self) {
        // (What was deleted while it ran cannot be started again: it is unknown to who joins later, and stays where it is.)
        let cues: Vec<CueId> = self.cues().iter().map(|cue| cue.id).collect();
        let (start, began) = (Instant::now(), self.pretence.lock().unwrap().compared.len());
        loop {
            let pretence = self.pretence.lock().unwrap();
            let since = pretence.compared.get(began..).unwrap_or_default();
            let last = since.iter().rev().take(ALIKE);
            let close = |offset: &jq_core::Offset| {
                offset.paused || offset.secs.abs() < 0.06 || !cues.contains(&offset.cue)
            };
            let alike = |compared: &jq_core::Compared| {
                compared.judged
                    && compared.repairs.is_empty()
                    && !compared.lacks.iter().any(|cue| cues.contains(cue))
                    && compared.offsets.iter().all(close)
            };
            if since.len() >= ALIKE && last.clone().all(|(_, compared)| alike(compared)) {
                return;
            }
            let last: Vec<_> = last.map(|(_, compared)| compared.clone()).collect();
            drop(pretence);
            if start.elapsed() > PATIENCE {
                // (Not held on to in a panic, or the show thread would fail as well.)
                let compared = self.pretence.lock().unwrap().compared.clone();
                let repaired = compared.iter().enumerate().filter(|(_, (_, is))| !is.repairs.is_empty());
                let repaired: Vec<_> =
                    repaired.map(|(i, (at, is))| (i, start - *at, &is.repairs, &is.offsets)).collect();
                let active = self.told.lock().unwrap().state.run.active.clone();
                panic!(
                    "not alike, {began} to {}: {last:#?}\nrepaired: {repaired:#?}\nplays: {active:#?}\n{:#?}\n{:#?}",
                    compared.len(),
                    self.cues(),
                    self.state()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[track_caller]
    fn until_plays(&self, cues: &[CueId]) {
        self.until("what plays", |told| {
            told.state.run.active.iter().map(|active| active.cue).eq(cues.iter().copied())
        });
    }
}

/// The two that follow each other have the same show and play the same.
#[track_caller]
pub(super) fn same(leader: &Computer, backup: &Computer) {
    backup.until_phase(Phase::Following);
    backup.until_alike();
    let show = |of: &Computer| of.told.lock().unwrap().view.as_ref().map(|view| view.show.clone());
    assert_eq!(show(leader), show(backup));
    let cues: Vec<CueId> = leader.cues().iter().map(|cue| cue.id).collect();
    let known = |of: &Computer| {
        let active = of.told.lock().unwrap().state.run.active.clone();
        active.into_iter().filter(|active| cues.contains(&active.cue)).collect::<Vec<_>>()
    };
    let (one, other) = (known(leader), known(backup));
    // (Each tells it in its own time that a cue has begun or is over, also at the end of a fade.)
    let turns = |active: &ActiveState| {
        !active.paused && (active.elapsed < TURNS || active.remaining.is_some_and(|left| left < TURNS))
    };
    for (here, there) in [(&one, &other), (&other, &one)] {
        let alone = here.iter().find(|is| !turns(is) && there.iter().all(|active| active.cue != is.cue));
        assert!(alone.is_none(), "plays on one only: {alone:#?}\nof {one:#?}\n{other:#?}");
    }
}

#[test]
fn a_backup_joins_in_the_middle_of_everything() {
    let (pair, cues) = with_sounds("joins", &[20.0, 21.0, 22.0]);
    let Pair { primary, backup, lan, dir } = pair;
    primary.act(Action::StartCue(cues[0]));
    primary.act(Action::StartCue(cues[1]));
    backup.until_plays(&cues[..2]);
    let folder = backup.crash();
    primary.act(Action::PauseCue(cues[1]));
    primary.act(Action::StartCue(cues[2]));
    let mut control = Vec::new();
    for db in [-3.0, -6.0] {
        control.push(Control::Volume { cue: cues[0], db, fade: 1.0, relative: false });
    }
    control.into_iter().for_each(|control| primary.backend.send(Request::Control(control)).unwrap());
    let added = primary.add_wait();
    primary.act(Action::StartCue(added));
    std::thread::sleep(Duration::from_millis(500));
    let backup = start(&lan, "backup", &folder);
    backup.until_phase(Phase::Following);
    backup.until_plays(&cues);
    backup.until_runs(added, true);
    same(&primary, &backup);
    // It is where the primary is, not at the beginning, and what is paused there is here.
    let told = backup.told.lock().unwrap();
    assert!(told.state.run.active[0].elapsed > 0.5 && told.state.run.active[1].paused);
    assert!((told.state.run.active[0].level_db + 6.0).abs() < 0.1);
    drop(told);
    // How far apart the two are is told.
    backup.until_state("apart", |state| {
        state.together.as_ref().is_some_and(|together| together.apart_ms.is_some_and(|ms| ms < 60))
    });
    Pair { primary, backup, lan, dir }.end();
}

/// Whatever is on its way as the backup joins is done once.
#[test]
fn nothing_is_lost_or_done_twice_as_the_backup_joins() {
    let (pair, cues) = with_sounds("once", &[30.0]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    let id = cues[0];
    pair.lan.network.set_delay(Duration::from_millis(20), Duration::from_millis(20));
    let mut all = cues.clone();
    primary.act(Action::StartCue(id));
    for _ in 0..4 {
        pair.lan.network.cut();
        pair.lan.network.rejoin();
        // Each step moves the level by as much, so one too many or too few would be seen.
        for i in 0..40 {
            primary.act(if i % 9 < 5 { Action::VolumeDown(id) } else { Action::VolumeUp(id) });
            if i % 10 == 5 {
                all.push(primary.add_wait());
                primary.act(Action::StartCue(*all.last().unwrap()));
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        backup.until_phase(Phase::Following);
        same(primary, backup);
        let level = |of: &Computer| {
            let told = of.told.lock().unwrap();
            told.state.run.active.iter().map(|active| active.level_db).collect::<Vec<_>>()
        };
        let (one, other) = (level(primary), level(backup));
        assert!(one.len() == 1 && one[0] > -100.0);
        assert!(one.iter().zip(&other).all(|(one, other)| (one - other).abs() < 0.01), "{one:?} {other:?}");
    }
    backup.until_cues(&all);
    pair.end();
}

/// What came of a cable that was out for a while, while the show went on.
#[test]
fn after_a_lost_link_the_backup_is_where_the_primary_is() {
    let (pair, mut cues) = with_sounds("stalled", &[25.0, 26.0]);
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::StartCue(cues[0]));
    backup.until_plays(&cues[..1]);
    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    primary.act(Action::StopCue(cues[0]));
    primary.act(Action::StartCue(cues[1]));
    primary.edit(EditOp::Delete { ids: vec![cues.remove(0)] }).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(plays(backup).len(), 1, "it plays on");
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    backup.until_cues(&cues);
    same(primary, backup);
    backup.until_plays(&cues);
    pair.end();
}

/// Planned takeovers while cues run: neither computer has a gap, and what plays is never begun anew.
#[test]
fn taking_over_back_and_forth_leaves_no_gap() {
    let (pair, cues) = with_sounds("forth", &[60.0, 61.0]);
    let (one, other) = (&pair.primary, &pair.backup);
    one.act(Action::StartCue(cues[0]));
    one.act(Action::StartCue(cues[1]));
    other.until_plays(&cues);
    same(one, other);
    let over = AtomicBool::new(false);
    let watched = |computer: &Computer| {
        let mut before: Option<(Instant, Vec<(CueId, f64)>)> = None;
        while !over.load(Ordering::Relaxed) {
            let (at, now) = (Instant::now(), plays(computer));
            assert_eq!(now.len(), 2);
            if let Some((then, before)) = &before {
                for ((cue, was), (same, is)) in before.iter().zip(&now) {
                    assert_eq!(cue, same);
                    // (The state is told 20 times a second, later on a busy machine.)
                    let off = is - was - at.saturating_duration_since(*then).as_secs_f64();
                    assert!(off.abs() < 0.5 && is >= was, "{was} {is} {off}");
                }
            }
            before = Some((at, now));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    std::thread::scope(|scope| {
        scope.spawn(|| watched(one));
        scope.spawn(|| watched(other));
        let (mut leader, mut backup) = (one, other);
        for round in 0..6 {
            backup.call(Call::TakeOver { by_control: false }).unwrap();
            leader.until_phase(Phase::Following);
            if round % 2 == 0 {
                // It joins the other one, and gets its place.
                leader.until_phase(Phase::Following);
                (leader, backup) = (backup, leader);
            } else {
                // It takes the lead back at once.
                leader.call(Call::TakeOver { by_control: false }).unwrap();
            }
            same(leader, backup);
            assert_eq!(leader.state().role, RedundancyRole::Primary);
        }
        over.store(true, Ordering::Relaxed);
    });
    pair.end();
}

/// The two change places by messages, any of which may be late or lost: two that both listen would never meet.
#[test]
fn changing_places_may_go_wrong_halfway() {
    let (pair, cues) = pair("halfway");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    pair.lan.network.set_delay(Duration::from_millis(150), Duration::ZERO);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::StoodDown);
    // Its user takes the lead back before the other one has answered that it may join.
    std::thread::sleep(Duration::from_millis(50));
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Following);
    let roles = || (primary.state().role, backup.state().role);
    assert_eq!(roles(), (RedundancyRole::Primary, RedundancyRole::Backup));
    primary.until_phase(Phase::Leading);
    // The answer is lost.
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    primary.until_phase(Phase::StoodDown);
    backup.until_state("changed", |state| state.role == RedundancyRole::Primary);
    pair.lan.network.cut();
    pair.lan.network.rejoin();
    same(backup, primary);
    assert_eq!(roles(), (RedundancyRole::Backup, RedundancyRole::Primary));
    pair.end();
}

/// The primary that was dead comes back while the other one leads and plays.
#[test]
fn a_former_primary_joins_in_the_middle() {
    let (pair, mut cues) = with_sounds("former", &[30.0, 31.0]);
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    primary.act(Action::StartCue(cues[0]));
    backup.until_plays(&cues[..1]);
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.edits();
    cues.push(backup.add_wait());
    backup.act(Action::StartCue(cues[1]));
    backup.act(Action::StartCue(cues[2]));
    let primary = start(&lan, "primary", &folder);
    let file = folder.join("show/Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    primary.until_phase(Phase::Following);
    primary.until_cues(&cues);
    same(&backup, &primary);
    primary.until_plays(&cues[..2]);
    primary.until_runs(cues[2], true);
    // And leads again, with all of it.
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Following);
    primary.act(Action::StopCue(cues[0]));
    primary.until_plays(&cues[1..2]);
    backup.until_plays(&cues[1..2]);
    Pair { primary, backup, lan, dir }.end();
}

/// Its user is asked which show counts at once, not only when nothing runs on the backup any more.
#[test]
fn a_restarted_primary_is_asked_for_its_show_while_the_backup_plays_on() {
    let (pair, mut cues) = pair("newer");
    let Pair { primary, backup, lan, dir } = pair;
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    cues.push(primary.add_wait());
    backup.until_cues(&cues);
    let folder = primary.crash();
    let file = folder.join("Hamlet/Hamlet.jqshow");
    let _ = std::fs::remove_file(ShowFile::load(&file).unwrap().autosave_path());
    backup.until_phase(Phase::OnItsOwn);
    let primary = start(&lan, "primary", &folder);
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    primary.until_state("asks", |state| {
        matches!(&state.question, Some(Question::Version { mine, theirs, diverged: false })
            if theirs.changes > 0 && theirs.at > 0 && mine.changes == 0)
    });
    backup.until_state("asks too", |state| {
        state.question == Some(Question::PrimaryRestarted) && state.lacks.contains(&NotReady::PlaysOn)
    });
    primary.call(Call::Answer(Answer::Theirs)).unwrap();
    primary.until_cues(&cues);
    std::thread::sleep(Duration::from_millis(300));
    backup.until_runs(cues[0], true);
    assert_eq!((backup.state().phase, primary.state().question), (Phase::OnItsOwn, None));
    backup.call(Call::Answer(Answer::Follow)).unwrap();
    // It is what the primary is now: nothing runs.
    backup.until_runs(cues[0], false);
    same(&primary, &backup);
    Pair { primary, backup, lan, dir }.end();
}

#[test]
fn both_go_by_what_both_have_room_for() {
    let (pair, cues) = pair("limits");
    let Pair { primary, backup, lan, dir } = pair;
    let able = |reverb_cost, stretchers| {
        move |pretended: &mut pulse::Pretended| {
            pretended.able = Some(Able { reverb_cost, stretchers });
        }
    };
    primary.pretend(able(0.01, 6));
    backup.pretend(able(0.03, 9));
    let agreed = |of: &Computer, reverbs: usize, stretchers: usize| {
        of.until_state("agreed", |state| {
            state.limits.is_some_and(|limits| {
                (limits.reverbs.agreed(), limits.stretchers.agreed()) == (Some(reverbs), Some(stretchers))
            })
        });
    };
    let reverbs = jq_core::most_reverbs(0.03).unwrap();
    [&primary, &backup].into_iter().for_each(|of| agreed(of, reverbs, 6));
    let limits = primary.state().limits.unwrap();
    assert!(limits.reverbs.is_by_other() && !limits.stretchers.is_by_other());
    let limits = backup.state().limits.unwrap();
    assert!(!limits.reverbs.is_by_other() && limits.stretchers.is_by_other());
    // It stays without a link, after a takeover and after a restart.
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    primary.backend.ask_blocking(Request::Save, PATIENCE).unwrap();
    let folder = primary.crash();
    backup.until_phase(Phase::OnItsOwn);
    agreed(&backup, reverbs, 6);
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Leading);
    agreed(&backup, reverbs, 6);
    lan.network.cut();
    let primary = start(&lan, "primary", &folder);
    primary.pretend(able(0.01, 6));
    let file = folder.join("Hamlet/Hamlet.jqshow");
    primary.backend.ask_blocking(|reply| Request::Open(file, reply), PATIENCE).unwrap();
    agreed(&primary, reverbs, 6);
    lan.network.rejoin();
    primary.until_phase(Phase::Following);
    // Until the pair is no more, on both.
    backup.call(Call::Unpair).unwrap();
    for computer in [&primary, &backup] {
        computer.until_state("alone", |state| state.limits.is_none());
    }
    Pair { primary, backup, lan, dir }.end();
}
