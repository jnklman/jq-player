//! Two runners with the same show: what is done to one is told to the other, which hears of it a little later and has to
//! come to the same.

use std::collections::VecDeque;

use super::*;
use crate::mirror::{Choice, Did, GoWay, Left, Place, Playhead, Skipped, Started, ValueOf};

mod anything;
mod cost;
mod drift;
mod messages;
mod rare;
mod rearranged;
mod repair;
mod stretchers;
mod timecode;

/// How long the way takes, in ms.
enum Way {
    Constant(u64),
    /// Up to 40 ms, by a seed.
    Jitter(fastrand::Rng),
    /// Nothing gets through but every 70 ms.
    Bursts,
}

impl Way {
    fn arrives(&mut self, sent: u64) -> u64 {
        match self {
            Self::Constant(ms) => sent + *ms,
            Self::Jitter(rng) => sent + rng.u64(..=40),
            Self::Bursts => sent.next_multiple_of(70),
        }
    }
}

/// What there is, by names that say all but the numbers.
type View = Vec<(String, Vec<f64>)>;

/// So many times 10 ms are looked at.
const LATELY: usize = 17;

enum Sent {
    Told(Box<Told>, Option<Before>),
    Show(Box<Show>, Before),
    /// All that runs, and when that was so.
    Report(Box<RunnerSnapshot>, Instant),
}

/// What ran on the first when a command came.
struct Before {
    names: Vec<String>,
    passes: Vec<(CueId, Option<u32>)>,
    /// Something was as good as over.
    ends: bool,
}

impl Before {
    fn of(rig: &Rig) -> Self {
        let state = rig.runner.state(rig.now());
        let left = state.active.iter().filter_map(|cue| cue.remaining);
        let left = left.chain(state.fading.iter().map(|fade| fade.remaining));
        let ends = left.chain(state.waiting.iter().map(|wait| wait.remaining)).any(|left| left < 0.1);
        Self { names: names(rig), passes: passes(rig), ends }
    }

    /// A command that did `did` may come to something else, as `rig` is elsewhere by more than the time.
    fn races(&self, rig: &Rig, told: Option<&Told>) -> bool {
        let pauses = |told: &Told| {
            matches!(told.did, Did::Act(Action::PauseCue(_) | Action::PauseAll))
                || told.choices.contains(&Choice::Paused(true))
        };
        self.names != names(rig)
            || told.is_some_and(|told| told.did == Did::Jump) && self.passes != passes(rig)
            // It may end before the pause gets to it.
            || told.is_some_and(pauses) && self.ends
            // A jump just then: where it is over already, what follows has begun, while the other still plays what the
            // jump leaves of it (a stretched one for 0.2 s) and goes on after that.
            || told.is_some_and(|told| told.did == Did::Jump) && self.ends
    }
}

/// The one that is operated and the one that follows.
struct Pair {
    lead: Rig,
    beside: Rig,
    way: Way,
    on_way: VecDeque<(u64, Sent)>,
    /// What the other could not do.
    missed: Vec<(Told, Missed)>,
    /// What each command came to, as it was told.
    told: Vec<Told>,
    /// What runs was not the same on both when a command was done: since when.
    raced: Option<u64>,
    /// Both in the last time, if that is `watched`; the latest first.
    lately: [VecDeque<View>; 2],
    watched: bool,
    /// The other hears nothing.
    deaf: bool,
    /// The first tells all that runs every so many ms.
    reports: Option<u64>,
    /// What came of it.
    compared: Vec<Compared>,
    /// No time passes while a file is read. The loader threads know nothing of the simulated time: on a busy machine
    /// seconds of it could go by meanwhile, in which a voice that waits for its file is missing.
    loads_at_once: bool,
    /// How much faster the sound card of the other one runs, and the part of a frame that is due.
    ppm: f64,
    due: f64,
}

/// What runs, without any numbers.
fn names(rig: &Rig) -> Vec<String> {
    cue_storm::running(rig).into_iter().map(|(name, _)| name).collect()
}

/// Which passes of loops are played.
fn passes(rig: &Rig) -> Vec<(CueId, Option<u32>)> {
    let active = rig.runner.state(rig.now()).active;
    active.into_iter().map(|cue| (cue.cue, cue.pass.map(|pass| pass.pass))).collect()
}

/// All there is to compare: what runs, the playhead, the page, stopwatches, busses, effects, what rings on.
fn view(rig: &Rig) -> View {
    let mut all = cue_storm::running(rig);
    // (How far a short cue is differs by much within the delay; the time it has run is compared.)
    // Paused in a move, the two stay as far apart as they were: at another level, maybe in the next pass.
    for (what, values) in all.iter_mut().filter(|(_, values)| values.len() == 5) {
        values[1] = 0.0;
        if what.contains(cue_storm::PAUSED) {
            values[2] = 0.0;
        }
    }
    let state = rig.runner.state(rig.now());
    all.push((format!("{:?} {:?} {:?}", state.page, state.repeat, state.any_paused), Vec::new()));
    for watch in state.stopwatches {
        all.push((format!("{} {}", watch.id, watch.running), Vec::new()));
        let elapsed = rig.runner.watch_secs(&watch.id, rig.now());
        all.push((watch.id, vec![elapsed]));
    }
    let effects = |all: &mut View, of: &str, effects: Vec<EffectState>| {
        for effect in effects {
            // (What a cue adds has an id of its own on each.)
            let name = effect.added.map_or_else(|| format!("{:?}", effect.id), |name| format!("{name:?}"));
            let what = format!("{of} {name} {} {}", effect.off, effect.differs);
            // (As a share of the range.)
            let values = effect.values.iter().map(|value| {
                let (min, max) = value.value.range().into_inner();
                (value.now - min) / (max - min)
            });
            all.push((what, std::iter::once(effect.share).chain(values).collect()));
        }
    };
    for bus in state.busses {
        all.push((format!("{} {}", bus.id, bus.muted), vec![bus.level_db.max(-60.0) / 60.0]));
        effects(&mut all, &bus.id, bus.effects);
    }
    for cue in state.active {
        effects(&mut all, &format!("{:?}", cue.cue), cue.effects);
        let pass = cue.pass.filter(|_| !cue.paused).map(|pass| (pass.pass, pass.vamp));
        all.push((format!("{:?} {pass:?} {}", cue.cue, cue.has_next), vec![f64::from(cue.transpose) / 12.0]));
    }
    all.push((format!("GO {:?}", rig.runner.last_list_go()), Vec::new()));
    all.extend(state.tails.iter().map(|tail| (format!("rings {:?} {}", tail.cue, tail.paused), Vec::new())));
    all
}

impl Pair {
    fn new(cues: Vec<Cue>) -> Self {
        Self::with(Show { cues, ..Show::default() }, Way::Constant(30))
    }

    fn with(show: Show, way: Way) -> Self {
        let rig = || Rig::with(show.clone(), EngineConfig::new(RATE, 2));
        let (mut lead, mut beside) = (rig(), rig());
        // The callbacks and ticks of the two don't come together.
        (beside.t0, beside.ms) = (lead.t0, 3);
        lead.runner.seed_shuffle(1);
        beside.runner.seed_shuffle(2);
        lead.runner.set_telling(Some(lead.t0));
        let (on_way, missed, told) = (VecDeque::new(), Vec::new(), Vec::new());
        let (raced, lately, watched) = (None, Default::default(), false);
        let mut pair = Self {
            lead,
            beside,
            way,
            on_way,
            missed,
            told,
            raced,
            lately,
            watched,
            deaf: false,
            reports: None,
            compared: Vec::new(),
            loads_at_once: false,
            ppm: 0.0,
            due: 0.0,
        };
        // What it begins with is there from the start.
        pair.send();
        pair.on_way.iter_mut().for_each(|(at, _)| *at = 0);
        pair.receive();
        pair
    }

    fn queue(&mut self, sent: Sent) {
        let last = self.on_way.back().map_or(0, |(at, _)| *at);
        let arrives = self.way.arrives(self.lead.ms).max(last);
        self.on_way.push_back((arrives, sent));
    }

    fn send(&mut self) {
        self.send_after(None);
    }

    /// `before`: what ran before the command, for what it is told as (the last).
    fn send_after(&mut self, mut before: Option<Before>) {
        let told = self.lead.runner.take_told();
        let count = told.len();
        for (i, told) in told.into_iter().enumerate() {
            assert_eq!(told.number, self.told.last().map_or(1, |last| last.number + 1));
            self.told.push(told.clone());
            // As it goes over the line.
            let packed = rmp_serde::to_vec_named(&told).unwrap();
            let told = rmp_serde::from_slice(&packed).unwrap();
            let before = if i + 1 == count { before.take() } else { None };
            if self.deaf {
                continue;
            }
            self.queue(Sent::Told(Box::new(told), before));
        }
    }

    fn receive(&mut self) {
        while self.on_way.front().is_some_and(|(at, _)| *at <= self.beside.ms) {
            let Some((_, sent)) = self.on_way.pop_front() else { return };
            let now = self.beside.now();
            let races = match &sent {
                Sent::Told(told, before) => {
                    before.as_ref().is_some_and(|before| before.races(&self.beside, Some(told)))
                }
                Sent::Show(_, before) => before.races(&self.beside, None),
                Sent::Report(..) => false,
            };
            if races {
                self.raced = Some(self.beside.ms);
            }
            match sent {
                Sent::Told(told, _) => {
                    if let Err(missed) = self.beside.runner.obey(&told, now) {
                        self.missed.push((*told, missed));
                    }
                }
                Sent::Show(show, _) => self.beside.runner.set_show(*show),
                Sent::Report(snapshot, of) => {
                    let compared = self.beside.runner.compare(&snapshot, now - of, now);
                    self.compared.push(compared);
                }
            }
        }
    }

    fn act(&mut self, action: Action) {
        self.operate(|rig| rig.act(action));
    }

    fn control(&mut self, control: Control) {
        self.operate(|rig| {
            let now = rig.now();
            rig.runner.control(control, now);
        });
    }

    fn operate(&mut self, command: impl FnOnce(&mut Rig)) {
        let before = Before::of(&self.lead);
        command(&mut self.lead);
        self.send_after(Some(before));
    }

    fn set_show(&mut self, show: Show) {
        let before = Before::of(&self.lead);
        self.lead.runner.set_show(show.clone());
        self.queue(Sent::Show(Box::new(show), before));
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 10 {
            if self.loads_at_once {
                self.lead.runner.finish_loading();
                self.beside.runner.finish_loading();
            }
            self.lead.run(10);
            self.send();
            if self.reports.is_some_and(|every| self.lead.ms.is_multiple_of(every)) {
                let now = self.lead.now();
                self.queue(Sent::Report(Box::new(repair::sent(&self.lead.runner.snapshot(now))), now));
            }
            self.due += 10.0 * (1.0 + self.ppm / 1e6);
            let frames = self.due as usize;
            self.due -= frames as f64;
            self.beside.mixer.process(&mut vec![0.0; frames * 2]);
            self.beside.ms += 10;
            // (As the first does what it is told after a tick.)
            let now = self.beside.now();
            self.beside.runner.tick(now);
            self.receive();
            if self.watched {
                for (lately, rig) in self.lately.iter_mut().zip([&self.lead, &self.beside]) {
                    lately.truncate(LATELY - 1);
                    lately.push_front(view(rig));
                }
            }
        }
    }

    fn is_alike(&self) -> bool {
        cue_storm::alike(&view(&self.lead), &view(&self.beside))
    }

    /// What was there on one of them 80 ms ago and has been for as long before and since, and never like that on the other
    /// meanwhile: (first, other).
    fn apart(&self) -> [View; 2] {
        [0, 1].map(|of| {
            let Some(then) = self.lately[of].get(LATELY / 2) else { return Vec::new() };
            let stays = |what: &str| self.lately[of].iter().all(|was| was.iter().any(|(is, _)| is == what));
            // (Each value for itself: a fade may have come later than the start.)
            let there = |(what, values): &(String, Vec<f64>)| {
                let others = || self.lately[1 - of].iter().flatten().filter(|(is, _)| is == what);
                let near = |i: usize| {
                    others().any(|(_, is)| is.get(i).is_some_and(|is| (is - values[i]).abs() < 0.08))
                };
                others().next().is_some() && (0..values.len()).all(near)
            };
            then.iter().filter(|one| stays(&one.0) && !there(one)).cloned().collect()
        })
    }

    /// Runs for `ms`, after which both have to be alike, and nothing was missed.
    #[track_caller]
    fn agree_after(&mut self, ms: u64) {
        self.run(ms);
        // (What the first has just ended or started comes a little later.)
        (0..10).for_each(|_| {
            if !self.is_alike() {
                self.run(10)
            }
        });
        assert!(self.missed.is_empty(), "{:?}", self.missed);
        let (lead, beside) = (view(&self.lead), view(&self.beside));
        assert!(cue_storm::alike(&lead, &beside), "{lead:#?}\n{beside:#?}");
    }

    /// Runs until something of the first is over that still runs beside it.
    fn run_until_over(&mut self, number: &str) {
        for _ in 0..1000 {
            if active_state(&self.lead, number).is_none() {
                break;
            }
            self.run(10);
        }
        assert!(active_state(&self.lead, number).is_none(), "ends");
        assert!(active_state(&self.beside, number).is_some(), "still runs");
    }

    fn id(&self, number: &str) -> CueId {
        id_of(&self.lead, number)
    }

    fn told_last(&self) -> &Did {
        &self.told.last().unwrap().did
    }
}

fn with_cue(mut cue: Cue, change: impl FnOnce(&mut Cue)) -> Cue {
    change(&mut cue);
    cue
}

#[test]
fn nothing_is_told_unless_somebody_listens() {
    let mut rig = Rig::new(vec![shuffled(Shuffle::PerPass, true), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.act(Action::Panic);
    rig.run(500);
    assert!(rig.runner.take_told().is_empty() && !rig.runner.is_telling());
    rig.runner.set_telling(Some(rig.t0));
    rig.act(Action::StopAll);
    assert!(!rig.runner.take_told().is_empty());
    rig.runner.set_telling(None);
    rig.act(Action::Go);
    assert!(rig.runner.take_told().is_empty());
}

/// Each way a GO on a running cue can go, with the cue just over on the first.
#[test]
fn a_cue_that_has_just_ended_starts_anew_whatever_its_second_trigger() {
    for second in [
        SecondTrigger::Ignore,
        SecondTrigger::Pause,
        SecondTrigger::Stop,
        SecondTrigger::FadeOut,
        SecondTrigger::Restart,
    ] {
        for direct in [false, true] {
            let mut pair = Pair::new(vec![with_second(sound("1", "len300.wav"), second)]);
            let id = pair.id("1");
            pair.act(Action::StartCue(id));
            pair.run_until_over("1");
            pair.act(Action::SetPlayhead(id));
            pair.act(if direct { Action::StartCue(id) } else { Action::Go });
            pair.agree_after(100);
            assert_eq!(pair.beside.active(), ["1"], "{second:?}");
            assert!(elapsed(&pair.beside, "1") < 0.12);
        }
    }
}

#[test]
fn what_follows_a_cue_that_has_just_ended_comes_on_both() {
    let mut pair =
        Pair::new(vec![with_follow(sound("1", "len300.wav"), FollowWhen::End), sound("2", "len900.wav")]);
    let id = pair.id("1");
    pair.act(Action::Go);
    pair.run_until_over("1");
    pair.act(Action::StartCue(id));
    pair.agree_after(100);
    assert_eq!(sorted(pair.beside.active()), ["1", "2"]);
}

#[test]
fn a_second_trigger_a_resume_and_a_load_go_the_same_way() {
    let mut pair = Pair::new(vec![
        with_second(sound("1", "len3000.wav"), SecondTrigger::Pause),
        sound("2", "len3000.wav"),
    ]);
    [&mut pair.lead, &mut pair.beside].into_iter().for_each(|rig| know_lengths(rig, &["len3000.wav"]));
    let (first, second) = (pair.id("1"), pair.id("2"));
    pair.act(Action::StartCue(first));
    pair.agree_after(200);
    pair.act(Action::StartCue(first));
    pair.agree_after(200);
    assert!(active_state(&pair.beside, "1").unwrap().paused);
    pair.act(Action::Go);
    pair.agree_after(200);
    assert!(!active_state(&pair.beside, "1").unwrap().paused);
    pair.act(Action::LoadAt(second, 1000));
    pair.agree_after(200);
    assert!(active_state(&pair.beside, "2").unwrap().paused);
    pair.act(Action::Go);
    pair.agree_after(200);
    assert!((elapsed(&pair.beside, "2") - 1.2).abs() < 0.05);
}

#[test]
fn repeats_and_the_playhead_after_them_are_the_same() {
    let last = sound("4", "len900.wav");
    let mut pair = Pair::new(vec![
        with_repeat(sound("1", "len100.wav"), Repeat::Times(3), SecondTrigger::Restart),
        with_follow(sound("2", "len200.wav"), FollowWhen::Start),
        go_to("3", Some(last.id), true),
        last,
    ]);
    for done in [1, 2] {
        // As the cue ends on the first alone.
        pair.act(Action::Go);
        pair.run_until_over("1");
        assert_eq!(repeat_state(&pair.beside).unwrap().done, done);
    }
    pair.act(Action::Go);
    pair.agree_after(60);
    assert_eq!(pair.beside.playhead().as_deref(), Some("2"));
    pair.act(Action::Go);
    pair.agree_after(60);
    assert!(pair.beside.active().contains(&"4".into()));
    pair.act(Action::PlayheadPrev);
    pair.act(Action::PlayheadPrev);
    pair.agree_after(60);
    pair.act(Action::GoCue(pair.id("1")));
    pair.agree_after(60);
}

#[test]
fn toggles_come_to_what_they_came_to() {
    let mut pair = Pair::new(vec![sound("1", "len300.wav"), sound("2", "len3000.wav")]);
    let (first, second) = (pair.id("1"), pair.id("2"));
    pair.act(Action::StartCue(first));
    pair.act(Action::StartCue(second));
    pair.run(100);
    pair.act(Action::PauseCue(second));
    pair.run_until_over("1");
    // The first resumes, as nothing plays; the other still plays something.
    pair.act(Action::TogglePauseAll);
    pair.agree_after(100);
    assert!(!active_state(&pair.beside, "2").unwrap().paused);
    pair.act(Action::TogglePauseCue(second));
    pair.agree_after(100);
    assert!(active_state(&pair.beside, "2").unwrap().paused);
}

#[test]
fn a_loop_is_left_after_the_same_pass() {
    // Right after a pass has begun on the first, where the other is still at the end of the one before.
    for ms in (300..620).step_by(10) {
        for (level, mode) in [
            (LoopLevel::Innermost, ExitMode::LoopEnd),
            (LoopLevel::Innermost, ExitMode::Immediate),
            (LoopLevel::All, ExitMode::LoopEnd),
        ] {
            let vamps = vamped("1", "len900.wav", &[(0.1, 0.3), (0.4, 0.5)], &[]);
            let id = vamps.id;
            let exit = ExitLoop { mode, level, stop: false };
            let leave = with_second(vamps, SecondTrigger::ExitLoop { exit });
            let mut pair = Pair::new(vec![leave, sound("2", "len50.wav")]);
            pair.act(Action::StartCue(id));
            pair.run(ms);
            pair.act(Action::StartCue(id));
            pair.agree_after(200);
            pair.act(Action::ExitLoopCue(id));
            pair.agree_after(200);
        }
    }
}

#[test]
fn a_counted_loop_left_early_is_left_on_both() {
    let mut pair = Pair::new(vec![counted("1", 5)]);
    let id = pair.id("1");
    pair.act(Action::Go);
    pair.run(1010);
    pair.act(Action::ExitLoopCue(id));
    pair.agree_after(500);
    assert_eq!(active_state(&pair.beside, "1").unwrap().pass.unwrap().pass, 2);
    pair.run(560);
    assert!(pair.lead.active().is_empty() && pair.beside.active().is_empty());
}

#[test]
fn a_playlist_goes_on_to_the_same_item() {
    // Around the end of the first item and the gap after it.
    for ms in (60..260).step_by(10) {
        for (gap, fade) in [(0.0, 0.0), (0.06, 0.0), (0.06, 0.05)] {
            let mut list =
                playlist("1", &["len100.wav", "len700.wav", "len900.wav", "len900.wav"], gap, false);
            let CueKind::Playlist(own) = &mut list.kind else { unreachable!() };
            own.fade_out = fade;
            let id = list.id;
            let mut pair = Pair::new(vec![list]);
            pair.act(Action::Go);
            pair.run(ms);
            pair.act(Action::NextItem(id));
            pair.agree_after(200);
        }
    }
}

#[test]
fn a_paused_playlist_goes_on_paused() {
    let mut pair = Pair::new(vec![playlist("1", &["len100.wav", "len700.wav", "len900.wav"], 0.0, false)]);
    let id = pair.id("1");
    pair.act(Action::Go);
    pair.run(60);
    pair.act(Action::PauseAll);
    pair.act(Action::NextItem(id));
    pair.agree_after(100);
    assert_eq!(item(&pair.beside), Some((1, 3)));
    pair.act(Action::ResumeAll);
    pair.agree_after(100);
}

#[test]
fn a_second_panic_or_oops_stops_though_the_fade_is_over_there() {
    for (first, second) in [(Action::Panic, Action::Panic), (Action::Oops, Action::Oops)] {
        let mut pair = Pair::new(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
        // The settings are not asked: they may differ, or change on the way.
        let settings = LocalSettings { panic_fade: 0.2, ..pair.beside.runner.settings().clone() };
        pair.beside.runner.set_settings(settings);
        pair.act(Action::Go);
        pair.act(Action::Go);
        pair.run(100);
        pair.act(first);
        pair.agree_after(500);
        assert!(!pair.beside.active().is_empty(), "fades over a second");
        pair.act(second);
        pair.agree_after(100);
        assert_eq!(pair.beside.active().len(), usize::from(second == Action::Oops));
    }
}

#[test]
fn an_oops_takes_back_the_same_go() {
    let mut pair = Pair::new(vec![
        with_follow(sound("1", "len9000.wav"), FollowWhen::After { secs: 0.1 }),
        sound("2", "len9000.wav"),
        sound("3", "len9000.wav"),
    ]);
    let third = pair.id("3");
    pair.act(Action::Go);
    pair.run(30);
    pair.act(Action::StartCue(third));
    pair.run(200);
    pair.act(Action::Oops);
    pair.agree_after(1500);
    assert_eq!(pair.beside.active(), ["3"]);
    assert_eq!(pair.beside.playhead().as_deref(), Some("1"));
}

#[test]
fn steps_and_relative_values_come_to_the_same() {
    let mut pair = Pair::new(vec![sound("1", "len90000.wav")]);
    let cue = pair.id("1");
    let settings = LocalSettings {
        volume_step_db: 7.0,
        pan_step: 0.7,
        rate_step: 30.0,
        jump_forward: 2.0,
        ..pair.beside.runner.settings().clone()
    };
    pair.beside.runner.set_settings(settings);
    pair.act(Action::Go);
    pair.run(100);
    for action in
        [Action::VolumeDown(cue), Action::PanLeft(cue), Action::RateUp(cue), Action::JumpForward(cue)]
    {
        pair.act(action);
        pair.act(action);
        pair.agree_after(300);
    }
    // In the middle of a fade each is somewhere else.
    pair.control(Control::Reset { cue, fade: 0.0 });
    pair.run(100);
    pair.control(Control::Volume { cue, db: -40.0, fade: 1.0, relative: false });
    pair.run(500);
    pair.control(Control::Volume { cue, db: -3.0, fade: 0.0, relative: true });
    pair.control(Control::Pan { cue, pan: 1.0, fade: 1.0, relative: false });
    pair.control(Control::Rate { cue, rate: Some(50.0), transpose: Some(5.0), relative: false, fade: 1.0 });
    pair.run(500);
    pair.control(Control::Pan { cue, pan: -0.3, fade: 0.0, relative: true });
    pair.control(Control::Rate { cue, rate: Some(5.0), transpose: Some(1.0), relative: true, fade: 0.0 });
    pair.run(300);
    let [lead, beside] = [&pair.lead, &pair.beside].map(|rig| active_state(rig, "1").unwrap());
    assert_eq!((lead.level_db, lead.pan), (beside.level_db, beside.pan));
    assert_eq!((lead.rate, lead.transpose), (beside.rate, beside.transpose));
    pair.control(Control::Volume { cue, db: f64::NEG_INFINITY, fade: 0.0, relative: false });
    pair.control(Control::Position { cue, to: PositionTo::Relative { secs: -1.0 } });
    pair.agree_after(200);
}

#[test]
fn stopwatches_show_the_same() {
    let watch = |id: &str| Stopwatch { id: id.into(), name: id.into(), countdown: None };
    let show = Show { stopwatches: vec![watch("a"), watch("b")], ..Show::default() };
    let mut pair = Pair::with(show, Way::Bursts);
    let act = |pair: &mut Pair, watch: &str, action| {
        pair.control(Control::Stopwatch { watch: watch.into(), action });
    };
    for _ in 0..20 {
        act(&mut pair, "a", StopwatchAction::Start);
        pair.run(130);
        act(&mut pair, "a", StopwatchAction::Stop);
        pair.run(50);
    }
    act(&mut pair, "b", StopwatchAction::Restart);
    pair.agree_after(300);
    let elapsed = |rig: &Rig| rig.runner.watch_secs("a", rig.now());
    assert!((elapsed(&pair.lead) - elapsed(&pair.beside)).abs() < 1e-6, "nothing adds up");
    let told = pair.told.len();
    act(&mut pair, "a", StopwatchAction::Stop);
    act(&mut pair, "gone", StopwatchAction::Start);
    assert_eq!(pair.told.len(), told, "both change nothing");
}

#[test]
fn a_held_cue_is_let_go_of() {
    let held = |number: &str, second| {
        with_cue(with_second(sound(number, "len9000.wav"), second), |cue| cue.release_trigger = true)
    };
    let mut pair = Pair::new(vec![held("1", SecondTrigger::Stop), held("2", SecondTrigger::Pause)]);
    let (first, second) = (pair.id("1"), pair.id("2"));
    pair.act(Action::StartCue(first));
    pair.act(Action::StartCue(second));
    pair.agree_after(100);
    assert_eq!(pair.beside.runner.held_cues(), [first, second]);
    pair.act(Action::ReleaseCue(first));
    pair.agree_after(100);
    assert_eq!(pair.beside.active(), ["2"]);
    assert_eq!(pair.beside.runner.held_cues(), [second]);
    // The other takes over: nobody holds anything any more.
    let now = pair.beside.now();
    pair.beside.runner.release_held(now);
    pair.beside.run(50);
    assert!(active_state(&pair.beside, "2").unwrap().paused && pair.beside.runner.held_cues().is_empty());
    pair.beside.runner.release_held(now);
    assert!(active_state(&pair.beside, "2").unwrap().paused, "only once");
}

#[test]
fn a_cue_held_until_it_was_over_is_not_held_any_more() {
    let cue = with_cue(sound("1", "len100.wav"), |cue| {
        (cue.release_trigger, cue.second_trigger) = (true, SecondTrigger::Restart);
    });
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::StartCue(id_of(&rig, "1")));
    rig.run(200);
    assert!(rig.runner.held_cues().is_empty());
    let now = rig.now();
    rig.runner.release_held(now);
    assert!(rig.active().is_empty());
}

#[test]
fn busses_and_their_effects_follow() {
    let delay = || Effect::new(EffectKind::Delay(Delay::default()));
    let bus = Bus { effects: vec![delay()].into(), ..Bus::new("aux", "aux") };
    let own = bus.effects[0].id;
    let adds = EffectCue {
        chain: vec![Effect::new(EffectKind::Reverb(Reverb::default()))].into(),
        ..EffectCue::new(Targets::BusEffects { bus_effects: "aux".into() })
    };
    let mut show = Show { cues: vec![control("1", CueKind::Effect(adds))], ..Show::default() };
    show.busses.push(bus);
    let mut pair = Pair::with(show, Way::Constant(30));
    let bus = || "aux".to_owned();
    pair.control(Control::BusLevel { bus: bus(), db: -40.0, fade: 1.0, relative: false });
    pair.run(500);
    pair.control(Control::BusLevel { bus: bus(), db: 3.0, fade: 0.0, relative: true });
    pair.control(Control::BusMute { bus: bus(), muted: None });
    assert_eq!(*pair.told_last(), Did::Control(Control::BusMute { bus: bus(), muted: Some(true) }));
    pair.control(Control::BusEffectOff { bus: bus(), effect: own, off: None });
    pair.agree_after(200);
    pair.act(Action::Go);
    pair.agree_after(200);
    let added = |rig: &Rig| {
        let state = rig.runner.state(rig.now());
        state.busses[1].effects.iter().find(|effect| effect.added.is_some()).cloned().unwrap()
    };
    let effect = added(&pair.lead).id;
    pair.control(Control::BusEffectOff { bus: bus(), effect, off: None });
    pair.agree_after(200);
    assert!(added(&pair.beside).off);
    let (effect, value) = (EffectRef::first(EffectType::Delay), EffectValue::Time);
    pair.control(Control::BusEffect { bus: bus(), effect, to: EffectTo::On(None), fade: 0.0 });
    let to = EffectTo::Value { value, to: 0.1, relative: true };
    pair.control(Control::BusEffect { bus: bus(), effect, to, fade: 0.0 });
    pair.agree_after(200);
    // The level is saved: the live one is over.
    let mut show = pair.lead.runner.show().clone();
    show.busses[1].level_db = -9.0;
    pair.set_show(show);
    pair.lead.runner.follow_saved_level("aux");
    pair.agree_after(100);
    assert!((pair.beside.runner.state(pair.beside.now()).busses[1].level_db + 9.0).abs() < 1e-6);
    pair.control(Control::BusReset { bus: None });
    pair.agree_after(200);
}

#[test]
fn effects_of_cues_follow() {
    let cue = with_sound(sound("1", "len9000.wav"), |sound| {
        sound.effects = vec![Effect::new(EffectKind::Delay(Delay::default()))].into();
    });
    let mut pair = Pair::new(vec![cue]);
    let cue = pair.id("1");
    let effect = EffectRef::first(EffectType::Delay);
    pair.act(Action::Go);
    pair.run(50);
    let time = |to, fade, relative| Control::CueEffect {
        cue,
        effect,
        to: EffectTo::Value { value: EffectValue::Time, to, relative },
        fade,
    };
    pair.control(time(1.0, 1.0, false));
    pair.run(400);
    pair.control(time(0.05, 0.0, true));
    pair.control(Control::CueEffect { cue, effect, to: EffectTo::On(None), fade: 0.0 });
    pair.agree_after(200);
}

#[test]
fn the_page_is_the_same() {
    let show = Show {
        soundboard: vec![BoardPage::new("a".into()), BoardPage::new("b".into()), BoardPage::new("c".into())],
        ..Show::default()
    };
    let pages: Vec<PageId> = show.soundboard.iter().map(|page| page.id).collect();
    let mut pair = Pair::with(show, Way::Constant(30));
    pair.act(Action::PageNext);
    pair.act(Action::PageNext);
    pair.agree_after(50);
    assert_eq!(pair.beside.runner.page(), Some(pages[2]));
    assert_eq!(*pair.told_last(), Did::Act(Action::OpenPage(pages[2])));
    let told = pair.told.len();
    pair.act(Action::OpenPage(pages[2]));
    assert_eq!(pair.told.len(), told);
    pair.act(Action::ResetShow);
    pair.agree_after(50);
    assert_eq!(pair.beside.runner.page(), Some(pages[0]));
}

/// The other one's own setting is not asked, and a GO that is refused is not told.
#[test]
fn a_go_that_resets_the_show_resets_the_other_too() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav")]);
    let settings =
        LocalSettings { go_lockout: 0.3, go_resets_at_end: true, ..pair.lead.runner.settings().clone() };
    pair.lead.runner.set_settings(settings);
    pair.act(Action::Go);
    let told = pair.told.len();
    pair.act(Action::Go);
    assert_eq!(pair.told.len(), told, "locked out");
    pair.run(400);
    pair.act(Action::Go);
    assert_eq!(*pair.told_last(), Did::Act(Action::ResetShow));
    pair.agree_after(200);
    assert!(pair.beside.active().is_empty());
    assert_eq!(pair.beside.playhead().as_deref(), Some("1"));
}

#[test]
fn loads_and_starts_at_a_time_come_to_the_same() {
    let cues = || {
        vec![
            with_follow(sound("1", "len300.wav"), FollowWhen::End),
            with_cue(shuffled(Shuffle::PerPass, true), |cue| cue.number = "2".into()),
            sound("3", "len900.wav"),
        ]
    };
    for (start, ms) in [(false, 500), (true, 500), (false, 1700), (true, 1700)] {
        let mut pair = Pair::new(cues());
        for rig in [&mut pair.lead, &mut pair.beside] {
            let files = [300, 900];
            let files: Vec<String> =
                files.into_iter().chain(50..56).map(|frames| format!("len{frames}.wav")).collect();
            know_lengths(rig, &files.iter().map(String::as_str).collect::<Vec<_>>());
        }
        let secs = ms as f64 / 1000.0;
        // The cue at the playhead, which runs beside when it is over here.
        pair.act(Action::StartCue(pair.id("3")));
        pair.run_until_over("3");
        pair.control(if start {
            Control::StartAt { cue: None, secs }
        } else {
            Control::LoadAt { cue: None, secs }
        });
        assert!(pair.told.last().unwrap().needs_lengths());
        pair.agree_after(100);
        pair.act(Action::Go);
        pair.agree_after(150);
        pair.act(Action::StopAll);
        pair.act(Action::LoadAt(pair.id("1"), 100));
        pair.agree_after(100);
        // Refused, but it lets go of the load before.
        pair.act(Action::StartCue(pair.id("3")));
        pair.run(50);
        pair.act(Action::LoadAt(pair.id("3"), 100));
        assert_eq!(*pair.told_last(), Did::Unload);
        pair.agree_after(100);
    }
}

#[test]
fn shuffled_playlists_play_in_the_same_order() {
    for shuffle in [Shuffle::PerStart, Shuffle::PerPass] {
        for way in [Way::Constant(0), Way::Constant(40), Way::Bursts] {
            let next = with_cue(shuffled(shuffle, false), |cue| cue.number = "3".into());
            let show = Show {
                cues: vec![
                    shuffled(shuffle, true),
                    with_follow(sound("2", "len200.wav"), FollowWhen::End),
                    next,
                    with_repeat(sound("4", "len100.wav"), Repeat::Forever, SecondTrigger::Restart),
                ],
                ..Show::default()
            };
            let mut pair = Pair::with(show, way);
            let first = pair.id("1");
            pair.act(Action::Go);
            pair.act(Action::Go);
            let mut files = [Vec::new(), Vec::new()];
            for turn in 0..300 {
                pair.run(10);
                for (rig, files) in [&pair.lead, &pair.beside].into_iter().zip(&mut files) {
                    let state = active_state(rig, "1").and_then(|state| state.item);
                    let state = state.map(|item| (item.index, item.file));
                    if state.is_some() && files.last() != Some(&state) {
                        files.push(state);
                    }
                }
                if turn == 200 {
                    pair.act(Action::RestartCue(first));
                }
            }
            let [lead, beside] = files;
            assert!(lead.len() > 40);
            // (The other may be an item behind at the end.)
            assert!(beside.len() + 2 > lead.len() && lead.starts_with(&beside), "{lead:?}\n{beside:?}");
            assert_eq!(pair.lead.runner.list_starts(), pair.beside.runner.list_starts());
        }
    }
}

/// Loaded into its last item, a playlist needs its order no more: the other has to hear of it all the same.
#[test]
fn a_load_into_the_last_item_plays_the_same_file() {
    for seed in 0..8 {
        // Too far down the list for its order to be drawn ahead.
        let mut cues: Vec<Cue> = (2..12).map(|i| sound(&i.to_string(), "len50.wav")).collect();
        let list = with_cue(shuffled(Shuffle::PerStart, false), |cue| {
            let CueKind::Playlist(list) = &mut cue.kind else { unreachable!() };
            list.items.truncate(2);
            list.items[0].file = "len620.wav".into();
            list.items[1].file = "len990.wav".into();
        });
        let id = list.id;
        cues.push(list);
        let mut pair = Pair::new(cues);
        pair.lead.runner.seed_shuffle(seed);
        pair.beside.runner.seed_shuffle(seed + 100);
        for rig in [&mut pair.lead, &mut pair.beside] {
            know_lengths(rig, &["len50.wav", "len620.wav", "len990.wav"]);
        }
        pair.act(Action::LoadAt(id, 1100));
        pair.agree_after(50);
        let file =
            |rig: &Rig| active_state(rig, "1").and_then(|cue| cue.item).map(|item| (item.index, item.file));
        let remaining = |rig: &Rig| active_state(rig, "1").unwrap().remaining.unwrap();
        assert_eq!(file(&pair.lead).unwrap().0, 1);
        assert_eq!(file(&pair.lead), file(&pair.beside), "{seed}");
        assert!((remaining(&pair.lead) - remaining(&pair.beside)).abs() < 0.01, "{seed}");
    }
}

/// The other starts a playlist only when the first has drawn the order for the next start already.
#[test]
fn an_order_drawn_ahead_waits_for_its_start() {
    let cues = vec![with_cue(shuffled(Shuffle::PerStart, false), |cue| {
        cue.repeat = Repeat::Forever;
        cue.second_trigger = SecondTrigger::Restart;
    })];
    let mut pair = Pair::with(Show { cues, ..Show::default() }, Way::Constant(400));
    for _ in 0..8 {
        pair.act(Action::Go);
        pair.run(100);
    }
    pair.act(Action::PauseAll);
    pair.run(500);
    let item = |rig: &Rig| active_state(rig, "1").unwrap().item.unwrap();
    assert_eq!(item(&pair.lead).file, item(&pair.beside).file);
    let list = pair.id("1");
    assert!(pair.lead.runner.order_of(list).is_some());
    assert_eq!(pair.lead.runner.order_of(list), pair.beside.runner.order_of(list));
}

#[test]
fn what_does_nothing_is_not_told_nor_a_preview() {
    let mut pair = Pair::new(vec![
        sound("1", "len9000.wav"),
        with_cue(sound("2", "len9000.wav"), |cue| cue.disarmed = true),
    ]);
    let settings = LocalSettings { go_lockout: 1.0, ..pair.lead.runner.settings().clone() };
    pair.lead.runner.set_settings(settings);
    let (first, second) = (pair.id("1"), pair.id("2"));
    let gone = CueId::new();
    let nothing = [
        Action::StopCue(first),
        Action::FadeCue(first),
        Action::FadeBoard,
        Action::StopBoard,
        Action::PauseAll,
        Action::ResumeAll,
        Action::PauseCue(first),
        Action::KeepCue(first),
        Action::JumpBack(first),
        Action::NextItem(first),
        Action::ExitLoopCue(first),
        Action::ReleaseCue(first),
        Action::CancelFollow(first),
        Action::VolumeUp(first),
        Action::StartCue(second),
        Action::StartCue(gone),
        Action::GoCue(gone),
        Action::LoadAt(gone, 0),
        Action::Preview(first),
        Action::StopPreview,
        Action::Oops,
        Action::PageNext,
        Action::PlayheadPrev,
        Action::PlayheadToRunning,
    ];
    let told = pair.told.len();
    for action in nothing {
        pair.act(action);
        assert_eq!(pair.told.len(), told, "{action:?}: {:?}", pair.told.last());
    }
    pair.act(Action::Go);
    let told = pair.told.len();
    pair.act(Action::Go);
    assert_eq!(pair.told.len(), told, "locked out");
    pair.agree_after(50);
    // The disarmed cue only takes the playhead.
    pair.run(1000);
    pair.act(Action::Go);
    pair.agree_after(50);
}

/// The lockout is for the hand of the operator, not for what was let through already.
#[test]
fn the_lockout_does_not_hold_up_what_is_told() {
    let mut pair = Pair::with(
        Show { cues: vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")], ..Show::default() },
        Way::Bursts,
    );
    let settings = LocalSettings { go_lockout: 1.0, ..pair.beside.runner.settings().clone() };
    pair.beside.runner.set_settings(settings);
    pair.act(Action::Go);
    pair.run(20);
    pair.act(Action::Go);
    pair.agree_after(200);
    assert_eq!(pair.beside.active().len(), 2);
    assert_eq!(pair.beside.runner.go_rejected(), 0);
}

#[test]
fn what_is_not_there_is_reported_and_the_rest_done() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    let mut show = pair.lead.runner.show().clone();
    show.cues.remove(0);
    pair.beside.runner.set_show(show);
    pair.act(Action::Go);
    pair.act(Action::Go);
    pair.run(100);
    let missed: Vec<Missed> = pair.missed.iter().map(|(_, missed)| *missed).collect();
    assert_eq!(missed, [Missed::Gone]);
    assert_eq!(pair.beside.active(), ["2"]);
    // Something that does not run there.
    pair.missed.clear();
    let now = pair.beside.now();
    pair.beside.runner.handle(Action::StopAll, now);
    pair.act(Action::JumpForward(pair.id("2")));
    pair.run(100);
    assert_eq!(pair.missed[0].1, Missed::NotRunning);
}

#[test]
fn what_was_done_can_be_read() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    let (first, second) = (pair.id("1"), pair.id("2"));
    for action in [
        Action::Go,
        Action::SetPlayhead(first),
        Action::StartCue(second),
        Action::TogglePauseCue(first),
        Action::StopCue(second),
        Action::PlayheadNext,
        Action::VolumeUp(first),
        Action::Panic,
        Action::StopAll,
    ] {
        pair.act(action);
        pair.run(20);
    }
    let done: Vec<Commanded> = pair.told.iter().filter_map(Told::commanded).collect();
    let expected = [
        Commanded::Go(first),
        Commanded::Playhead(Some(first)),
        Commanded::Start(second),
        Commanded::Pause(first),
        Commanded::Stop(second),
        Commanded::Playhead(Some(second)),
        Commanded::Other,
        Commanded::Panic,
        Commanded::StopAll,
    ];
    assert_eq!(done, expected);
}

/// Another output is opened: the counting goes on.
#[test]
fn a_new_engine_goes_on_telling() {
    let mut pair = Pair::new(vec![sound("1", "len100.wav"), sound("2", "len100.wav")]);
    pair.act(Action::Go);
    pair.agree_after(300);
    for rig in [&mut pair.lead, &mut pair.beside] {
        let mut next = Rig::with(rig.runner.show().clone(), EngineConfig::new(RATE, 2));
        (next.ms, next.t0) = (rig.ms, rig.t0);
        rig.runner.carry_over(&mut next.runner);
        (rig.runner, rig.mixer) = (next.runner, next.mixer);
    }
    pair.act(Action::SetPlayhead(pair.id("2")));
    pair.act(Action::Go);
    pair.agree_after(50);
    assert_eq!(pair.beside.active(), ["2"]);
}

/// Every form there is, with infinite numbers, comes out of the format as it went in.
#[test]
fn all_that_is_told_survives_the_way() {
    let (cue, page) = (CueId::new(), PageId::new());
    let bus = || "main".to_owned();
    let effect = EffectRef::first(EffectType::Eq);
    let to = EffectTo::Value { value: EffectValue::BandFreq { band: 2 }, to: f64::INFINITY, relative: true };
    let actions = [
        Action::Go,
        Action::StopAll,
        Action::ResetShow,
        Action::OpenPage(page),
        Action::StartCue(cue),
        Action::LoadAt(cue, u64::MAX),
        Action::PauseAll,
    ];
    let controls = [
        Control::FadeAll { time: 1.5 },
        Control::LoadAt { cue: None, secs: 1.0 },
        Control::StartAt { cue: Some(cue), secs: 1.0 },
        Control::FadeCue { cue, time: 0.1 },
        Control::Volume { cue, db: f64::NEG_INFINITY, fade: 0.0, relative: false },
        Control::Pan { cue, pan: -1.0, fade: 0.0, relative: true },
        Control::Position { cue, to: PositionTo::Mark { index: 3 } },
        Control::Reset { cue, fade: 0.3 },
        Control::Rate { cue, rate: Some(120.0), transpose: None, relative: false, fade: 0.0 },
        Control::Stopwatch { watch: bus(), action: StopwatchAction::Restart },
        Control::BusLevel { bus: bus(), db: f64::NEG_INFINITY, fade: 0.0, relative: false },
        Control::BusMute { bus: bus(), muted: Some(true) },
        Control::BusEffectOff { bus: bus(), effect: EffectId::new(), off: None },
        Control::CueEffect { cue, effect, to, fade: 0.0 },
        Control::BusEffect { bus: bus(), effect, to: EffectTo::On(Some(false)), fade: 0.0 },
        Control::BusReset { bus: None },
    ];
    let did = [
        Did::Go { cue, repeat_done: 2 },
        Did::Load { cue, secs: 1.0 / 3.0, start: true },
        Did::Unload,
        Did::Panic { secs: None },
        Did::Oops { go: 3, cue, secs: Some(0.5) },
        Did::Stop { cues: vec![cue] },
        Did::Fade { cues: vec![cue, CueId::new()], secs: 5.0 },
        Did::Jump,
        Did::Playhead,
        Did::BusEffectOff { bus: bus(), effect: EffectId::new(), added: Some(effect), off: true },
        Did::Saved { bus: bus(), effect: Some(EffectId::new()) },
        Did::Drawn { cue, start: 2, count: 3, per_pass: true, from: 3, files: vec![2, 0, 1] },
        Did::Begun(vec![(cue, 7)]),
    ];
    let voice = (cue, Some(4));
    let choices = vec![
        Choice::Went(GoWay::Resumed),
        Choice::Went(GoWay::Second),
        Choice::Went(GoWay::Pass),
        Choice::Went(GoWay::On),
        Choice::Started(cue, Started::Anew),
        Choice::Started(cue, Started::Again),
        Choice::Started(cue, Started::Resumed),
        Choice::Started(cue, Started::Second),
        Choice::Started(cue, Started::Refused),
        Choice::Begun(cue, 2),
        Choice::Paused(true),
        Choice::Skipped(cue, Skipped::Ends(1)),
        Choice::Skipped(cue, Skipped::Begins { step: 2, paused: true }),
        Choice::Jump(vec![Place { voice, secs: 0.1, back: true, elapsed: 2.5 }]),
        Choice::Left(vec![Left { voice, exits: 1, cut_short: false, pass: Some((0, 2)), secs: 0.7 }]),
        Choice::Value(ValueOf::Level((cue, None)), f64::NEG_INFINITY),
        Choice::Value(ValueOf::Pan(voice), 0.1),
        Choice::Value(ValueOf::Rate(voice), 99.9),
        Choice::Value(ValueOf::Transpose(voice), 1.0),
        Choice::Value(ValueOf::Send(voice, bus()), f64::NEG_INFINITY),
        Choice::Value(ValueOf::Effect(voice), 440.0),
        Choice::Value(ValueOf::Bus(bus()), f64::INFINITY),
        Choice::Value(ValueOf::BusEffect(bus()), 0.0),
        Choice::Stopwatch(bus(), 12.345, true),
    ];
    let all = did.into_iter().chain(actions.map(Did::Act)).chain(controls.map(Did::Control));
    for (i, did) in all.enumerate() {
        let playhead =
            (i % 2 == 0).then_some(Playhead { cue: Some(cue), repeat_done: 2, go: Some((3, cue)) });
        let choices = if i % 3 == 0 { choices.clone() } else { Vec::new() };
        let go = (i % 5 == 0).then_some(i as u64);
        let told = Told { number: 9, at: Duration::from_nanos(1_234_567_891), did, go, choices, playhead };
        let packed = rmp_serde::to_vec_named(&told).unwrap();
        assert_eq!(rmp_serde::from_slice::<Told>(&packed).unwrap(), told);
    }
}

/// What an oops takes back of each kind is taken back on both.
#[test]
fn an_oops_comes_to_the_same_for_every_kind_of_cue() {
    let one = vamped("1", "len9000.wav", &[(0.5, 1.5)], &[]);
    let on = || Targets::Cues(vec![one.id]);
    let mut level = fade("2", on(), VolumeAction::FadeTo, Some(0.5));
    let CueKind::Volume(volume) = &mut level.kind else { panic!() };
    volume.volume_db = Some(-20.0);
    let kinds = [
        level,
        fade("2", on(), VolumeAction::FadeOut, Some(2.0)),
        fade("2", on(), VolumeAction::FadeOut, Some(0.1)),
        pan_cue("2", on(), -1.0, 0.5),
        rate_cue("2", on(), Some(150.0), None, 0.2),
        pause_cue("2", on(), PauseAction::Pause),
        position_cue("2", one.id, PositionTo::Absolute { secs: 5.0 }),
        exit_loop("2", one.id, ExitMode::LoopEnd),
        stop_cue("2", on()),
    ];
    for kind in kinds {
        let what = kind.kind.type_name();
        let mut pair = Pair::new(vec![one.clone(), kind, sound("3", "len9000.wav")]);
        pair.act(Action::Go);
        pair.agree_after(800);
        pair.act(Action::Go);
        pair.agree_after(300);
        pair.act(Action::Oops);
        pair.agree_after(1500);
        assert_eq!(pair.beside.playhead().as_deref(), Some("2"), "{what}");
        assert_eq!(pair.beside.active(), ["1"], "{what}");
        pair.agree_after(2000);
    }
}
