//! What fails, and what the backup makes of it.

use std::sync::MutexGuard;

use super::*;

/// Longer than any time a failure is waited for, but those of a computer that says what it waits for.
const LONG: Duration = Duration::from_millis(4500);

impl Computer {
    /// Its show thread stands still as long as the result is there (from the next thing it tells).
    fn hang(&self) -> MutexGuard<'_, Told> {
        let held = self.told.lock().unwrap();
        self.act(Action::PlayheadNext);
        held
    }

    #[track_caller]
    fn until_asked(&self, failure: Failure) {
        self.until_state(&format!("asks: {failure:?}"), |state| {
            state.trouble.is_some_and(|trouble| trouble.failure == failure && trouble.asks)
        });
    }

    #[track_caller]
    fn until_well(&self) {
        self.until_state("well again", |state| state.trouble.is_none());
    }

    /// For [`LONG`] nothing is asked, and it does not take over.
    #[track_caller]
    fn stays_calm(&self) {
        let start = Instant::now();
        while start.elapsed() < LONG {
            let state = self.state();
            assert_eq!((state.trouble, state.phase.leads()), (None, false));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// For [`LONG`] it does not take over by itself.
    #[track_caller]
    fn never_leads(&self) {
        let start = Instant::now();
        while start.elapsed() < LONG {
            assert!(!self.state().phase.leads());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn until_taken(&self, by: TakenBy) {
        self.until_state("took over", |state| state.taken.is_some_and(|taken| taken.by == by));
        assert_eq!(self.state().phase, Phase::Leading);
    }
}

fn plays(sound: Sound) -> impl FnOnce(&mut pulse::Pretended) {
    move |pretended| pretended.sound = Some(sound)
}

fn hears(tone: Tone) -> impl FnOnce(&mut pulse::Pretended) {
    move |pretended| pretended.tone = Some(tone)
}

#[test]
fn a_crash_and_a_dead_computer_are_asked_about() {
    for failure in [Failure::Crashed, Failure::Silent] {
        let (pair, cues) = pair("dies");
        let (primary, backup) = (&pair.primary, &pair.backup);
        primary.act(Action::Go);
        backup.until_runs(cues[0], true);
        // Also in automatic mode: a lost link alone may be the network.
        backup.mode(TakeoverMode::Automatic);
        match failure {
            Failure::Crashed => primary.machine.crash(),
            _ => primary.machine.power_off(),
        }
        backup.until_asked(failure);
        let state = backup.state();
        assert_eq!((state.phase, state.tone), (Phase::OnItsOwn, Tone::Unknown));
        assert_eq!(state.last_command.unwrap().what, jq_core::Commanded::Go(cues[0]));
        backup.until_runs(cues[0], true);
        backup.call(Call::KeepWaiting).unwrap();
        backup.until_state("only shown", |state| state.trouble.is_some_and(|trouble| !trouble.asks));
        backup.never_leads();
        backup.until_runs(cues[0], true);
        assert!(!backup.state().trouble.unwrap().asks);
        backup.call(Call::TakeOver { by_control: false }).unwrap();
        backup.until_taken(TakenBy::User);
        backup.until_well();
        pair.end();
    }
}

/// What answers at the primary's address says nothing of how the primary is, and cues run here.
#[test]
fn a_refusal_does_not_end_the_question() {
    let (pair, cues) = pair("refused");
    let Pair { primary, backup, lan, dir } = pair;
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    primary.crash();
    backup.until_asked(Failure::Crashed);
    let stranger = start(&lan, "primary", &dir.join("stranger"));
    stranger.become_role(RedundancyRole::Primary);
    backup.until_state("refused", |state| matches!(state.link, LinkState::Refused(_)));
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(1) {
        assert!(backup.state().trouble.is_some_and(|trouble| trouble.asks));
        std::thread::sleep(Duration::from_millis(5));
    }
    Pair { primary: stranger, backup, lan, dir }.end();
}

#[test]
fn a_show_thread_that_hangs_is_noticed_and_finds_itself_taken_over() {
    let (pair, cues) = pair("hangs");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let hangs = primary.hang();
    backup.until_asked(Failure::Hangs);
    // The link is there, and it still follows.
    assert_eq!((backup.state().phase, backup.state().link.clone()), (Phase::Following, LinkState::Connected));
    assert!(backup.state().peer.as_ref().unwrap().health.unwrap().hangs);
    drop(hangs);
    backup.until_well();

    let hangs = primary.hang();
    backup.until_asked(Failure::Hangs);
    // Pressed in vain, and still in the queue as the backup takes over.
    primary.act(Action::StartCue(cues[1]));
    backup.call(Call::TakeOver { by_control: true }).unwrap();
    backup.until_taken(TakenBy::Control);
    std::thread::sleep(Duration::from_millis(100));
    drop(hangs);
    primary.until_phase(Phase::StoodDown);
    primary.until_state("refused", |state| state.refused == 1);
    primary.until_runs(cues[1], false);
    backup.until_runs(cues[1], false);
    pair.end();
}

/// The whole program stood still, its link as well: it hears of the takeover before it does what was pressed meanwhile.
#[test]
fn a_program_that_stood_still_asks_first_whether_it_still_leads() {
    let (pair, cues) = pair("stood-still");
    let (primary, backup) = (&pair.primary, &pair.backup);
    let hangs = primary.hang();
    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    primary.act(Action::StartCue(cues[1]));
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Leading);
    pair.lan.network.rejoin();
    drop(hangs);
    primary.until_phase(Phase::StoodDown);
    primary.until_state("refused", |state| state.refused == 1);
    primary.until_runs(cues[1], false);
    pair.end();
}

#[test]
fn in_automatic_mode_a_hanging_primary_is_taken_over_from() {
    let (pair, _) = pair("hangs-automatic");
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.mode(TakeoverMode::Automatic);
    let hangs = primary.hang();
    backup.until_taken(TakenBy::Itself(Failure::Hangs));
    drop(hangs);
    primary.until_phase(Phase::StoodDown);
    pair.end();
}

#[test]
fn a_lost_interface_is_told_by_the_primary_itself() {
    let (pair, cues) = pair("sound");
    let (primary, backup) = (&pair.primary, &pair.backup);
    // The silent outputs of the tests never played, so nothing is lost.
    primary.until_state("not lost", |state| {
        state.peer.as_ref().unwrap().health.is_some_and(|health| health.sound == Sound::Absent)
    });
    for (sound, failure) in [(Sound::Lost, Failure::SoundLost), (Sound::Stands, Failure::SoundStands)] {
        primary.pretend(plays(sound));
        backup.until_asked(failure);
        assert_eq!(backup.state().phase, Phase::Following);
        primary.pretend(plays(Sound::Plays));
        backup.until_well();
    }
    // This one has no sound either: no reason to take over without asking.
    backup.mode(TakeoverMode::Automatic);
    primary.pretend(plays(Sound::Lost));
    backup.until_asked(Failure::SoundLost);
    primary.act(Action::Go);
    backup.until_runs(cues[0], true);
    backup.pretend(plays(Sound::Plays));
    backup.until_taken(TakenBy::Itself(Failure::SoundLost));
    primary.until_phase(Phase::StoodDown);
    // Its user takes the lead back although nothing is better: that is no reason to take over once more.
    primary.call(Call::TakeOver { by_control: false }).unwrap();
    backup.until_phase(Phase::Following);
    backup.stays_calm();
    // It works, and fails again.
    primary.pretend(plays(Sound::Plays));
    primary.until_state("told", |_| true);
    backup.until_state("plays", |state| {
        state.peer.as_ref().unwrap().health.is_some_and(|health| health.sound == Sound::Plays)
    });
    std::thread::sleep(Duration::from_millis(300));
    primary.pretend(plays(Sound::Lost));
    backup.until_taken(TakenBy::Itself(Failure::SoundLost));
    pair.end();
}

/// The table of what link and tone say together, in all modes.
#[test]
fn link_and_tone_together() {
    // The link is there, but not the tone: asks, and only then.
    let (pair, cues) = pair("tone");
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.mode(TakeoverMode::Automatic);
    backup.pretend(hears(Tone::Heard));
    backup.stays_calm();
    backup.pretend(hears(Tone::Gone));
    backup.until_asked(Failure::ToneGone);
    assert_eq!((backup.state().phase, backup.state().tone), (Phase::Following, Tone::Gone));
    backup.never_leads();
    backup.pretend(hears(Tone::Heard));
    backup.until_well();

    // A pulled cable: the primary plays, so there is nothing to ask, and all goes on once it is back.
    pair.lan.network.stall(true);
    backup.until_phase(Phase::OnItsOwn);
    primary.act(Action::Go);
    primary.until_runs(cues[0], true);
    backup.stays_calm();
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    backup.until_phase(Phase::Following);
    backup.until_runs(cues[0], true);

    // Both gone.
    backup.mode(TakeoverMode::Ask);
    primary.machine.power_off();
    backup.pretend(hears(Tone::Gone));
    backup.until_asked(Failure::Dead);
    backup.mode(TakeoverMode::Manual);
    backup.until_state("only shown", |state| state.trouble.is_some_and(|trouble| !trouble.asks));
    assert_eq!(backup.state().phase, Phase::OnItsOwn);
    backup.mode(TakeoverMode::Automatic);
    backup.until_taken(TakenBy::Itself(Failure::Dead));
    pair.end();
}

#[test]
fn what_is_meant_or_short_is_no_failure() {
    let (pair, _) = pair("calm");
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.mode(TakeoverMode::Automatic);
    backup.pretend(|pretended| (pretended.sound, pretended.tone) = (Some(Sound::Plays), Some(Tone::Heard)));
    // Another device is opened.
    primary.pretend(plays(Sound::Lost));
    std::thread::sleep(Duration::from_millis(1500));
    primary.pretend(plays(Sound::Plays));
    // A dropout of the network, with the tone at the same time.
    backup.pretend(hears(Tone::Gone));
    pair.lan.network.cut();
    std::thread::sleep(Duration::from_millis(300));
    pair.lan.network.rejoin();
    backup.pretend(hears(Tone::Heard));
    backup.stays_calm();
    backup.until_phase(Phase::Following);
    // The show is closed.
    primary.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
    primary.pretend(plays(Sound::Closed));
    backup.pretend(hears(Tone::Gone));
    backup.stays_calm();
    // Another one, and the program is closed.
    primary.new_show("Lear");
    let cue = primary.add_wait();
    primary.pretend(plays(Sound::Plays));
    backup.pretend(hears(Tone::Heard));
    backup.until_cues(&[cue]);
    backup.until_phase(Phase::Following);
    primary.backend.ask_blocking(Request::FinishLink, PATIENCE).unwrap();
    backup.pretend(hears(Tone::Gone));
    backup.until_phase(Phase::OnItsOwn);
    backup.stays_calm();
    pair.end();
}

/// A driver may take ten seconds, and says so.
#[test]
fn a_primary_that_waits_for_something_does_not_hang() {
    let (pair, _) = pair("waits");
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.mode(TakeoverMode::Automatic);
    // (Any thread that waits counts for the one that is watched.)
    let waiting = primary.pretence.lock().unwrap().waits.clone().unwrap().begin();
    let hangs = primary.hang();
    backup.until_state("waits", |state| {
        state.peer.as_ref().unwrap().health.is_some_and(|health| health.waits && !health.hangs)
    });
    backup.stays_calm();
    drop(waiting);
    backup.until_taken(TakenBy::Itself(Failure::Hangs));
    drop(hangs);
    pair.end();
}

#[test]
fn the_primary_sees_that_the_backup_is_gone() {
    let (pair, cues) = pair("alone");
    let (primary, backup) = (&pair.primary, &pair.backup);
    backup.machine.crash();
    primary.until_state("gone", |state| state.link == LinkState::Lost(jq_link::Lost::Closed));
    assert_eq!((primary.state().phase, primary.state().trouble), (Phase::Leading, None));
    primary.act(Action::Go);
    primary.until_runs(cues[0], true);
    pair.end();
}

/// While it can still be decided, not only after the takeover.
#[test]
fn what_was_not_sent_is_listed_before_a_takeover() {
    let (pair, _) = pair("held-back");
    let (primary, backup) = (&pair.primary, &pair.backup);
    primary.edit(EditOp::AddOsc { index: None, group: None }).unwrap();
    let mut cue = primary.cues().last().unwrap().clone();
    let CueKind::Osc(osc) = &mut cue.kind else { panic!() };
    osc.messages = vec![OscMessage { address: "/light".into(), args: Vec::new() }];
    cue.pre_wait = 1.5;
    let id = cue.id;
    primary.edit(EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    primary.act(Action::StartCue(id));
    backup.until("it waits", |told| told.state.run.waiting.iter().any(|waiting| waiting.cue == id));
    pair.lan.network.stall(true);
    backup.until_state("listed", |state| state.unsent.len() == 1);
    let listed = backup.state().unsent.clone();
    assert_eq!((listed[0].cue, backup.state().phase.leads()), (id, false));
    backup.call(Call::TakeOver { by_control: false }).unwrap();
    assert_eq!(backup.state().unsent[0].id, listed[0].id);
    // Heard of again, there is nothing to send from the one that has stood down.
    pair.lan.network.stall(false);
    pair.lan.network.rejoin();
    primary.until_phase(Phase::StoodDown);
    assert!(primary.state().unsent.is_empty());
    pair.end();
}
