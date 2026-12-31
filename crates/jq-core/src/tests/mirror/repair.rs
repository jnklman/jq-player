//! The one beside comes to what the first is: joining in the middle of anything, and where the two have come apart.

use super::*;
use crate::mirror::Repaired;

/// As it goes over the line.
pub(super) fn sent(snapshot: &RunnerSnapshot) -> RunnerSnapshot {
    rmp_serde::from_slice(&rmp_serde::to_vec_named(snapshot).unwrap()).unwrap()
}

/// So far two may be from each other in a file, in seconds: ticks and callbacks don't come together.
const NEAR: f64 = 0.025;
/// The same of what was done while both ran: a command takes 30 ms.
const DONE: f64 = NEAR + 0.03;

impl Pair {
    /// One that hears nothing until it joins.
    pub(super) fn deaf(cues: Vec<Cue>) -> Self {
        Self::deaf_with(Show { cues, ..Show::default() })
    }

    fn deaf_with(show: Show) -> Self {
        let mut pair = Self::with(show, Way::Constant(30));
        pair.deaf = true;
        pair
    }

    /// The other takes all over, 30 ms later, and hears of everything from then on.
    pub(super) fn join(&mut self) -> Compared {
        self.join_after(30)
    }

    fn join_after(&mut self, ms: u64) -> Compared {
        self.send();
        self.on_way.clear();
        self.deaf = false;
        let at = self.lead.now();
        let snapshot = sent(&self.lead.runner.snapshot(at));
        self.run(ms);
        let now = self.beside.now();
        let on_way = std::mem::take(&mut self.on_way);
        let compared = self.beside.runner.take_over_state(&snapshot, now - at, now);
        self.on_way = on_way;
        compared
    }

    /// The files it needs are read (which takes no time here).
    fn read(&mut self) {
        let now = self.beside.now();
        for _ in 0..400 {
            if !self.beside.runner.awaits_files() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            self.beside.runner.tick(now);
        }
    }

    /// What differs at this moment, as the runner sees it.
    pub(super) fn unlike(&mut self) -> Vec<String> {
        let (at, now) = (self.lead.now(), self.beside.now());
        let snapshot = sent(&self.lead.runner.snapshot(at));
        self.beside.runner.unlike(&snapshot, now - at, now)
    }

    /// From now on the other hears again what is done, and takes what was told before as done, though it is as it is.
    pub(super) fn join_quietly(&mut self) {
        self.send();
        self.on_way.clear();
        self.deaf = false;
        let done = self.told.last().map_or(0, |told| told.number);
        self.beside.runner.pass_over_told(done);
    }

    /// Both are the same, to the ear as well.
    #[track_caller]
    pub(super) fn is_same(&mut self) {
        self.is_within(DONE);
    }

    #[track_caller]
    fn is_within(&mut self, near: f64) {
        let unlike = self.unlike();
        assert!(unlike.is_empty(), "at {}: {unlike:#?}", self.lead.ms);
        let (lead, beside) = (view(&self.lead), view(&self.beside));
        assert!(cue_storm::alike(&lead, &beside), "{lead:#?}\n{beside:#?}");
        let (at, now) = (self.lead.now(), self.beside.now());
        let snapshot = self.lead.runner.snapshot(at);
        for offset in self.beside.runner.offsets_to(&snapshot, now - at, now) {
            assert!(offset.secs.abs() < near, "at {}: {offset:?}", self.lead.ms);
        }
    }

    /// (Something may just have begun on one of them.)
    pub(super) fn settle(&mut self) {
        for _ in 0..10 {
            if !self.unlike().is_empty() || !self.is_alike() {
                self.run(10);
            }
        }
    }

    /// Joins, is the same soon, and at every step for `ms` from then on but where something is just on its way.
    #[track_caller]
    pub(super) fn joins(&mut self, ms: u64) {
        let compared = self.join();
        self.read();
        assert!(compared.lacks.is_empty(), "{compared:?}");
        self.run(20);
        self.settle();
        self.is_within(NEAR);
        self.goes_on(ms);
    }

    #[track_caller]
    pub(super) fn goes_on(&mut self, ms: u64) {
        let mut unlike = 0;
        for _ in 0..ms / 10 {
            self.run(10);
            unlike = if self.unlike().is_empty() && self.is_alike() { 0 } else { unlike + 1 };
            if unlike >= 10 {
                let (lead, beside) = (view(&self.lead), view(&self.beside));
                let (at, unlike) = (self.lead.ms, self.unlike());
                panic!("at {at}: {unlike:?}\n{lead:#?}\n{beside:#?}");
            }
        }
        assert!(self.missed.is_empty(), "{:?}", self.missed);
        self.run(100);
        self.settle();
        self.is_same();
    }

    pub(super) fn repaired(&self) -> Vec<Repaired> {
        self.compared.iter().flat_map(|compared| compared.repairs.iter().map(|repair| repair.what)).collect()
    }
}

#[test]
fn a_cue_goes_on_where_it_is() {
    let mut pair = Pair::deaf(vec![sound("1", "len3000.wav"), sound("2", "len1000.wav")]);
    pair.act(Action::Go);
    pair.run(700);
    pair.joins(3000);
    pair.act(Action::Go);
    pair.goes_on(1200);
}

#[test]
fn what_runs_right_already_is_left_alone() {
    let mut pair = Pair::new(vec![sound("1", "len3000.wav"), sound("2", "len2000.wav")]);
    pair.act(Action::Go);
    pair.run(300);
    pair.deaf = true;
    // (With its file in memory it is started at once, not only once that is read.)
    let (next, now) = (pair.id("2"), pair.beside.now());
    for _ in 0..400 {
        if pair.beside.runner.is_armed(next) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        pair.beside.runner.tick(now);
    }
    pair.act(Action::Go);
    pair.run(100);
    let cue = pair.id("1");
    let voice = pair.beside.runner.voice_of(cue);
    let compared = pair.join();
    pair.read();
    let kinds: Vec<_> = compared.repairs.iter().map(|repair| repair.what).collect();
    assert_eq!(kinds, [Repaired::Started, Repaired::Playhead]);
    assert_eq!(pair.beside.runner.voice_of(cue), voice);
    pair.goes_on(3000);
}

#[test]
fn what_is_not_to_run_ends_and_nothing_follows_it() {
    let follows = with_follow(sound("1", "len1000.wav"), FollowWhen::End);
    let mut pair = Pair::deaf(vec![follows, sound("2", "len2000.wav"), sound("3", "len2000.wav")]);
    pair.beside.act(Action::Go);
    pair.beside.runner.tick(pair.beside.now());
    pair.run(200);
    let compared = pair.join();
    assert!(compared.repairs.iter().any(|repair| repair.what == Repaired::Stopped));
    pair.run(1500);
    pair.is_same();
    assert!(pair.beside.active().is_empty());
}

/// Paused where its last pass ends: it is not in the first one again.
#[test]
fn a_cue_paused_at_the_very_end_of_a_loop_is_in_its_last_pass() {
    let looped = with_sound(sound("1", "len400.wav"), |sound| sound.loop_mode = Repeat::Times(2));
    let mut pair = Pair::deaf(vec![looped]);
    pair.act(Action::Go);
    pair.run(600);
    pair.act(Action::PauseAll);
    pair.run(100);
    let pass = |rig: &Rig| active_state(rig, "1").and_then(|cue| cue.pass).map(|pass| pass.pass);
    assert_eq!(pass(&pair.lead), Some(2));
    let mut snapshot = pair.lead.runner.snapshot(pair.lead.now());
    snapshot.voices[0].at.secs = 0.4;
    pair.beside.runner.take_over_state(&snapshot, Duration::ZERO, pair.beside.now());
    pair.read();
    pair.run(100);
    assert_eq!(pass(&pair.beside), Some(2));
}

#[test]
fn a_paused_cue_stands_where_it_stands() {
    let mut pair = Pair::deaf(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
    pair.act(Action::Go);
    pair.act(Action::Go);
    pair.run(400);
    pair.act(Action::PauseCue(pair.id("1")));
    pair.run(300);
    pair.joins(300);
    pair.act(Action::ResumeAll);
    pair.goes_on(2000);
}

#[test]
fn levels_pans_and_speeds_are_as_they_were_set() {
    let mut pair = Pair::deaf(vec![with_speed(sound("1", "len9000.wav"), 100.0, false, 0.0)]);
    pair.act(Action::Go);
    pair.run(100);
    let cue = pair.id("1");
    pair.control(Control::Volume { cue, db: -12.0, fade: 0.0, relative: false });
    pair.control(Control::Pan { cue, pan: -0.5, fade: 0.0, relative: false });
    pair.control(Control::Rate { cue, rate: Some(80.0), transpose: None, relative: false, fade: 0.0 });
    pair.run(500);
    pair.joins(500);
    assert!((level_of(&pair.beside, "1") + 12.0).abs() < 0.1, "{}", level_of(&pair.beside, "1"));
    pair.control(Control::Reset { cue, fade: 0.5 });
    pair.goes_on(1000);
}

#[test]
fn a_transposed_cue_goes_on_transposed() {
    let mut pair = Pair::deaf(vec![with_speed(sound("1", "len9000.wav"), 100.0, true, 0.0)]);
    pair.act(Action::Go);
    pair.run(100);
    let cue = pair.id("1");
    pair.control(Control::Rate { cue, rate: Some(80.0), transpose: Some(2.0), relative: false, fade: 0.0 });
    pair.run(500);
    pair.join();
    pair.read();
    pair.run(200);
    // (The stretcher takes the file in blocks, which are long at the rate of the tests.)
    pair.is_within(0.1);
    let state = active_state(&pair.beside, "1").unwrap();
    assert!((state.transpose - 2.0).abs() < 0.01 && (state.rate - 80.0).abs() < 0.1, "{state:?}");
}

#[test]
fn fades_under_way_go_on() {
    let one = sound("1", "len9000.wav");
    let id = one.id;
    let cues = vec![
        one,
        fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(1.0)),
        pan_cue("3", Targets::Cues(vec![id]), 0.8, 1.2),
        rate_cue("4", Targets::Cues(vec![id]), Some(120.0), None, 1.4),
        fade("5", Targets::Cues(vec![id]), VolumeAction::FadeOut, Some(1.0)),
    ];
    let mut pair = Pair::deaf(cues);
    pair.act(Action::Go);
    pair.run(100);
    (0..3).for_each(|_| pair.act(Action::Go));
    pair.run(400);
    pair.joins(2000);
    // And one that stops it.
    pair.deaf = true;
    pair.act(Action::Go);
    pair.run(300);
    pair.joins(1500);
    assert!(pair.beside.active().is_empty());
}

#[test]
fn fades_that_are_held_go_on_once_let_go() {
    let one = sound("1", "len9000.wav");
    let two = fade("2", Targets::Cues(vec![one.id]), VolumeAction::FadeTo, Some(1.0));
    let mut pair = Pair::deaf(vec![one, two]);
    pair.act(Action::Go);
    pair.run(100);
    pair.act(Action::Go);
    pair.run(400);
    pair.act(Action::PauseAll);
    pair.run(200);
    pair.joins(300);
    pair.act(Action::ResumeAll);
    pair.goes_on(1500);
}

#[test]
fn a_cue_that_fades_in_and_one_that_fades_out_go_on() {
    let edges = |sound: &mut SoundCue| (sound.fade_in, sound.fade_out) = (1.0, 1.0);
    let mut pair = Pair::deaf(vec![with_sound(sound("1", "len3000.wav"), edges)]);
    pair.act(Action::Go);
    pair.run(400);
    pair.joins(300);
    pair.run(1800);
    pair.deaf = true;
    pair.beside.act(Action::StopAll);
    pair.run(50);
    pair.joins(1000);
}

#[test]
fn a_cue_that_is_being_faded_out_ends_at_the_same_time() {
    let mut pair = Pair::deaf(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    pair.act(Action::Go);
    pair.act(Action::Go);
    pair.run(100);
    pair.control(Control::FadeCue { cue: pair.id("1"), time: 1.0 });
    pair.run(400);
    pair.joins(800);
    assert_eq!(pair.beside.active(), ["2"]);
    pair.act(Action::Panic);
    pair.goes_on(3000);
}

#[test]
fn a_vamp_is_on_its_pass_and_left_with_it() {
    let mut pair = Pair::deaf(vec![vamped("1", "len3000.wav", &[(0.5, 1.0), (1.5, 2.0)], &[])]);
    pair.act(Action::Go);
    pair.run(1700);
    pair.joins(300);
    let pass = |rig: &Rig| active_state(rig, "1").unwrap().pass.map(|pass| pass.pass);
    assert!(pass(&pair.beside).is_some_and(|pass| pass > 1));
    pair.act(Action::ExitLoopCue(pair.id("1")));
    pair.goes_on(1200);
    // Left once already, and told to leave the next.
    pair.deaf = true;
    pair.act(Action::ExitLoopCue(pair.id("1")));
    pair.beside.act(Action::StopAll);
    pair.run(20);
    pair.joins(2000);
    assert!(pair.beside.active().is_empty());
}

#[test]
fn a_counted_loop_has_as_many_passes_left() {
    for ms in [300, 1300, 2300] {
        let mut pair = Pair::deaf(vec![counted("1", 4)]);
        pair.act(Action::Go);
        pair.run(ms);
        pair.joins(4000);
    }
    let mut pair = Pair::deaf(vec![counted("1", 9)]);
    pair.act(Action::Go);
    pair.run(300);
    pair.act(Action::ExitLoopCue(pair.id("1")));
    pair.run(20);
    pair.joins(2000);
}

#[test]
fn the_silence_between_two_passes_goes_on() {
    let twice = |sound: &mut SoundCue| (sound.loop_mode, sound.loop_gap) = (Repeat::Times(3), 0.6);
    for ms in [800, 1300, 1900] {
        let mut pair = Pair::deaf(vec![with_sound(sound("1", "len500.wav"), twice)]);
        pair.act(Action::Go);
        pair.run(ms);
        pair.joins(4000);
        assert!(pair.beside.active().is_empty());
    }
}

#[test]
fn a_playlist_goes_on_with_its_item_and_in_its_order() {
    for ms in [100, 450, 900, 1700] {
        let mut pair = Pair::deaf(vec![shuffled(Shuffle::PerPass, true), sound("2", "len300.wav")]);
        pair.act(Action::Go);
        pair.run(ms);
        pair.joins(4000);
        assert!(!pair.beside.active().is_empty());
        pair.act(Action::RestartCue(pair.id("1")));
        pair.goes_on(2000);
    }
}

#[test]
fn the_silence_before_the_next_item_goes_on_as_it_was_carried() {
    let mut pair = Pair::deaf(vec![playlist("1", &["len500.wav", "len700.wav"], 0.6, true)]);
    pair.act(Action::Go);
    pair.run(100);
    pair.control(Control::Volume { cue: pair.id("1"), db: -9.0, fade: 0.0, relative: false });
    pair.run(600);
    assert!(pair.lead.active().is_empty());
    pair.joins(3000);
    assert!(
        (pair.beside.runner.state(pair.beside.now()).active.first().map_or(-9.0, |cue| cue.level_db) + 9.0)
            .abs()
            < 0.1
    );
}

#[test]
fn what_follows_a_cue_comes_once() {
    for when in [
        FollowWhen::End,
        FollowWhen::BeforeEnd { secs: 0.3 },
        FollowWhen::AfterEnd { secs: 0.5 },
        FollowWhen::After { secs: 0.9 },
        FollowWhen::After { secs: 0.1 },
    ] {
        let mut pair =
            Pair::deaf(vec![with_follow(sound("1", "len1000.wav"), when), sound("2", "len800.wav")]);
        pair.act(Action::Go);
        pair.run(500);
        pair.joins(2500);
        assert!(pair.beside.active().is_empty());
    }
}

#[test]
fn a_follow_on_that_was_called_off_does_not_come() {
    let first = with_follow(sound("1", "len1000.wav"), FollowWhen::End);
    let mut pair = Pair::deaf(vec![first, sound("2", "len800.wav")]);
    pair.act(Action::Go);
    pair.run(300);
    pair.act(Action::CancelFollow(pair.id("1")));
    pair.run(100);
    pair.joins(1500);
    assert!(pair.beside.active().is_empty());
}

#[test]
fn a_wait_and_a_group_go_on() {
    let group = |mode| {
        let cues = vec![wait("1.1", 0.8), sound("1.2", "len600.wav"), sound("1.3", "len500.wav")];
        group_of("1", mode, cues)
    };
    for mode in [GroupMode::All, GroupMode::Sequence] {
        for ms in [200, 1000] {
            let mut pair = Pair::deaf(vec![
                with_follow(group(mode), FollowWhen::AfterEnd { secs: 0.2 }),
                sound("2", "len900.wav"),
            ]);
            pair.act(Action::Go);
            pair.act(Action::Go);
            pair.run(ms);
            pair.joins(3000);
        }
    }
}

#[test]
fn ducks_hold_what_they_lower() {
    let speech = with_others(
        sound("2", "len2000.wav"),
        OthersEffect { duck_db: -12.0, ..effect(OthersAction::Duck, 0.2) },
    );
    let mut pair = Pair::deaf(vec![sound("1", "len9000.wav"), speech]);
    pair.act(Action::Go);
    pair.act(Action::Go);
    pair.run(600);
    pair.joins(3000);
}

#[test]
fn stopwatches_the_playhead_and_the_page_are_taken_on() {
    let watch = Stopwatch { id: "a".into(), name: "a".into(), countdown: None };
    let cues = (1..5).map(|i| sound(&i.to_string(), "len500.wav")).collect();
    let soundboard = vec![BoardPage::new("one".into()), BoardPage::new("two".into())];
    let show = Show { cues, stopwatches: vec![watch], soundboard, ..Show::default() };
    let mut pair = Pair::deaf_with(show);
    pair.control(Control::Stopwatch { watch: "a".into(), action: StopwatchAction::Start });
    pair.act(Action::PlayheadNext);
    pair.act(Action::PlayheadNext);
    pair.act(Action::PageNext);
    pair.run(1500);
    pair.joins(500);
    assert_eq!(pair.beside.playhead().as_deref(), Some("3"));
}

#[test]
fn repeats_are_counted_on() {
    let repeats = with_repeat(sound("1", "len300.wav"), Repeat::Times(3), SecondTrigger::Restart);
    let mut pair = Pair::deaf(vec![repeats, sound("2", "len300.wav")]);
    pair.act(Action::Go);
    pair.run(400);
    pair.joins(100);
    for _ in 0..3 {
        pair.act(Action::Go);
        pair.goes_on(400);
    }
}

#[test]
fn busses_and_effects_are_as_they_were_moved() {
    let mut show = long_run::show(&mut long_run::Dice::new(3));
    show.busses.push(Bus::new("aux", "aux"));
    let mut pair = Pair::deaf_with(show);
    let level = Control::BusLevel { bus: "aux".into(), db: -6.0, fade: 0.0, relative: false };
    pair.control(level);
    pair.control(Control::BusLevel { bus: "main".into(), db: -20.0, fade: 2.0, relative: false });
    pair.control(Control::BusMute { bus: "aux".into(), muted: Some(true) });
    let effect = EffectRef::first(EffectType::Delay);
    let to = EffectTo::Value { value: EffectValue::Wet, to: 0.4, relative: false };
    pair.control(Control::BusEffect { bus: "main".into(), effect, to, fade: 1.0 });
    pair.run(700);
    pair.joins(2500);
    pair.control(Control::BusReset { bus: None });
    pair.goes_on(500);
}

#[test]
fn a_load_waits_for_its_go() {
    let first = with_follow(sound("1", "len3000.wav"), FollowWhen::After { secs: 0.5 });
    let mut pair = Pair::deaf(vec![first, sound("2", "len3000.wav"), sound("3", "len500.wav")]);
    [&mut pair.lead, &mut pair.beside]
        .into_iter()
        .for_each(|rig| know_lengths(rig, &["len3000.wav", "len500.wav"]));
    let first = pair.id("1");
    pair.act(Action::LoadAt(first, 1200));
    pair.run(100);
    assert_eq!(pair.lead.active().len(), 2);
    pair.joins(200);
    pair.act(Action::Go);
    pair.goes_on(3000);
}

#[test]
fn a_file_that_is_not_read_yet_starts_where_it_has_to_be_then() {
    let mut pair = Pair::deaf(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    let loader = pair.beside.loader.clone();
    let hang = loader.hang.lock().unwrap();
    let mut show = pair.lead.runner.show().clone();
    if let CueKind::Sound(sound) = &mut show.cues[0].kind {
        sound.file = "hanging9000.wav".into();
    }
    [&mut pair.lead, &mut pair.beside].into_iter().for_each(|rig| rig.runner.set_show(show.clone()));
    pair.lead.runner.finish_loading();
    assert!(pair.lead.runner.is_armed(pair.id("1")));
    pair.act(Action::Go);
    pair.run(100);
    let compared = pair.join();
    assert!(compared.lacks.is_empty());
    pair.run(200);
    assert!(pair.beside.active().is_empty());
    drop(hang);
    for _ in 0..40 {
        if pair.beside.active().is_empty() {
            std::thread::sleep(Duration::from_millis(20));
            pair.run(10);
        }
    }
    pair.run(20);
    pair.is_same();
}

#[test]
fn a_streamed_file_starts_once_it_is_read_there() {
    let chunk = jq_engine::stream::CHUNK_FRAMES;
    let mut pair = Pair::deaf(vec![sound("1", "stream.wav")]);
    for rig in [&mut pair.lead, &mut pair.beside] {
        // (Not `wait_armed`, with which the clocks of the two would come apart.)
        rig.runner.finish_loading();
        assert!(rig.runner.is_armed(id_of(rig, "1")));
        let path = jq_show::paths::resolve(Path::new("media"), "stream.wav");
        rig.runner.set_file_lengths([(path, 2.0 * chunk as f64 / f64::from(RATE))].into());
    }
    let second = |rig: &Rig| {
        for data in rig.loader.streams.lock().unwrap().iter() {
            data.store(1, vec![0.5; chunk * 2]);
        }
    };
    second(&pair.lead);
    let ms = chunk as u64 + 500;
    pair.act(Action::StartAt(pair.id("1"), ms));
    pair.run(300);
    assert!(pair.lead.render(10).iter().any(|sample| *sample > 0.1));
    let compared = pair.join();
    assert!(compared.lacks.is_empty());
    pair.run(200);
    assert!(pair.beside.active().is_empty(), "nothing is there yet to play");
    second(&pair.beside);
    pair.run(50);
    assert!(pair.beside.render(10).iter().any(|sample| *sample > 0.1));
    let (lead, beside) = (elapsed(&pair.lead, "1"), elapsed(&pair.beside, "1"));
    assert!((lead - beside).abs() < 0.05, "{lead} {beside}");
}

/// The same of one that plays, but elsewhere: it was begun anew for ever, each time as if the place had never been asked for.
#[test]
fn a_streamed_file_that_plays_elsewhere_is_moved_once_it_is_read_there() {
    let chunk = jq_engine::stream::CHUNK_FRAMES;
    let mut pair = Pair::new(vec![sound("1", "stream.wav")]);
    let id = pair.id("1");
    for rig in [&mut pair.lead, &mut pair.beside] {
        rig.runner.finish_loading();
        assert!(rig.runner.is_armed(id));
        let path = jq_show::paths::resolve(Path::new("media"), "stream.wav");
        rig.runner.set_file_lengths([(path, 2.0 * chunk as f64 / f64::from(RATE))].into());
    }
    let second = |rig: &Rig| {
        for data in rig.loader.streams.lock().unwrap().iter() {
            data.store(1, vec![0.5; chunk * 2]);
        }
    };
    second(&pair.lead);
    pair.deaf = true;
    pair.act(Action::StartAt(id, chunk as u64 + 500));
    pair.run(100);
    pair.deaf = false;
    pair.beside.act(Action::StartCue(id));
    pair.join();
    pair.run(100);
    assert!(elapsed(&pair.beside, "1") < 1.0, "it plays on where it is");
    assert!(pair.beside.runner.awaits_files());
    second(&pair.beside);
    pair.run(50);
    let (lead, beside) = (elapsed(&pair.lead, "1"), elapsed(&pair.beside, "1"));
    assert!((lead - beside).abs() < 0.05, "{lead} {beside}");
}

/// Joined while these cues ran, whose files are not here yet, and has taken over since.
fn taken_over_without_files(cues: Vec<Cue>, before: impl FnOnce(&mut Pair)) -> (Pair, impl Fn(&mut Pair)) {
    let mut pair = Pair::deaf(cues);
    pair.beside.runner.hold_messages(true);
    before(&mut pair);
    let files = pair.beside.runner.show().cues.iter().flat_map(Cue::media_files);
    let files = files.map(|file| jq_show::paths::resolve(Path::new("media"), file)).collect();
    pair.beside.runner.set_importing(files);
    pair.join();
    pair.run(300);
    pair.beside.runner.take_notices();
    // (As the show thread does, again and again.)
    (0..3).for_each(|_| pair.beside.runner.hold_messages(false));
    pair.deaf = true;
    pair.run(200);
    assert!(pair.beside.active().is_empty() && pair.beside.runner.awaits_files());
    (pair, |pair| {
        pair.beside.runner.set_importing(std::collections::HashSet::new());
        pair.read();
        pair.run(50);
    })
}

fn starts(pair: &mut Pair) {
    let ids: Vec<CueId> = pair.lead.runner.show().cues.iter().map(|cue| cue.id).collect();
    ids.into_iter().for_each(|id| pair.act(Action::StartCue(id)));
    pair.run(400);
}

fn not_taken_over(pair: &mut Pair) -> usize {
    let notices = pair.beside.runner.take_notices();
    notices.iter().filter(|notice| matches!(notice, Notice::NotTakenOver { .. })).count()
}

/// It sounded on the other one until that failed, and has to go on here.
#[test]
fn a_cue_that_waits_for_its_file_starts_after_a_takeover_too() {
    let (mut pair, read) = taken_over_without_files(vec![sound("1", "len9000.wav")], starts);
    // What else is done meanwhile does not matter.
    pair.beside.act(Action::PlayheadNext);
    read(&mut pair);
    assert_eq!(pair.beside.active(), ["1"]);
    let (lead, beside) = (elapsed(&pair.lead, "1"), elapsed(&pair.beside, "1"));
    assert!((lead - beside).abs() < 0.05, "{lead} {beside}");
    assert_eq!(not_taken_over(&mut pair), 0);
}

#[test]
fn what_the_operator_does_wins_over_a_cue_that_waits_for_its_file() {
    let two = || vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")];
    for action in [Action::StopAll, Action::FadeAll, Action::Panic, Action::ResetShow] {
        let (mut pair, read) = taken_over_without_files(two(), starts);
        pair.beside.act(action);
        read(&mut pair);
        assert!(pair.beside.active().is_empty(), "{action:?}");
        assert_eq!(not_taken_over(&mut pair), 0, "{action:?}");
    }
    for by_stop in [true, false] {
        let (mut pair, read) = taken_over_without_files(two(), starts);
        let id = pair.id("1");
        // Told to the others as well, as they may play it.
        pair.beside.runner.set_telling(Some(pair.beside.t0));
        pair.beside.runner.take_told();
        pair.beside.act(if by_stop { Action::StopCue(id) } else { Action::FadeCue(id) });
        assert_eq!(pair.beside.runner.take_told().len(), 1);
        read(&mut pair);
        assert_eq!(pair.beside.active(), ["2"]);
    }
    // Started anew, it plays from its beginning.
    let (mut pair, read) = taken_over_without_files(two(), starts);
    pair.beside.runner.set_importing(std::collections::HashSet::new());
    let id = pair.id("1");
    pair.beside.act(Action::StartCue(id));
    read(&mut pair);
    assert!(elapsed(&pair.beside, "1") < 0.3 && elapsed(&pair.beside, "2") > 0.8);
}

#[test]
fn a_cue_that_waits_for_its_file_can_be_paused() {
    let (mut pair, read) = taken_over_without_files(vec![sound("1", "len9000.wav")], starts);
    pair.beside.act(Action::PauseAll);
    let at = elapsed(&pair.lead, "1");
    pair.run(500);
    read(&mut pair);
    let paused = elapsed(&pair.beside, "1");
    assert!((paused - at).abs() < 0.05, "{paused} {at}");
    pair.run(300);
    assert_eq!(elapsed(&pair.beside, "1"), paused);
    pair.beside.act(Action::ResumeAll);
    pair.run(300);
    assert!((elapsed(&pair.beside, "1") - paused - 0.3).abs() < 0.03);

    // Paused there, and let go on here before it was to be heard.
    let (mut pair, read) = taken_over_without_files(vec![sound("1", "len9000.wav")], |pair| {
        starts(pair);
        pair.act(Action::PauseAll);
        pair.run(300);
    });
    pair.beside.act(Action::TogglePauseAll);
    pair.run(1000);
    read(&mut pair);
    let (lead, beside) = (elapsed(&pair.lead, "1"), elapsed(&pair.beside, "1"));
    assert!((beside - lead - 1.05).abs() < 0.05, "{lead} {beside}");
}

/// Its file does not come: the operator learns of it, and what waits for the cue goes on.
#[test]
fn a_cue_that_could_not_go_on_after_a_takeover_is_told() {
    let (mut pair, _) = taken_over_without_files(vec![sound("1", "len20000.wav")], starts);
    pair.run(8_000);
    assert_eq!(not_taken_over(&mut pair), 0);
    pair.run(3_000);
    assert_eq!(not_taken_over(&mut pair), 1);
    assert!(pair.beside.active().is_empty() && !pair.beside.runner.awaits_files());
    // One that cannot be read at all at once.
    let (mut pair, read) = taken_over_without_files(vec![sound("1", "len20000.wav")], |pair| {
        starts(pair);
        let mut show = pair.beside.runner.show().clone();
        if let CueKind::Sound(sound) = &mut show.cues[0].kind {
            sound.file = "missing.wav".into();
        }
        pair.beside.runner.set_show(show);
    });
    read(&mut pair);
    assert_eq!(not_taken_over(&mut pair), 1);
}

#[test]
fn a_file_that_is_not_here_is_told() {
    let mut pair = Pair::deaf(vec![sound("1", "len9000.wav")]);
    pair.act(Action::Go);
    pair.run(100);
    let mut show = pair.beside.runner.show().clone();
    if let CueKind::Sound(sound) = &mut show.cues[0].kind {
        sound.file = "missing.wav".into();
    }
    pair.beside.runner.set_show(show);
    pair.join();
    pair.read();
    let compared = pair.join();
    assert_eq!(compared.lacks, [pair.id("1")]);
    assert!(compared.repairs.iter().all(|repair| repair.what != Repaired::Started));
}

#[test]
fn a_cue_that_only_one_plays_is_repaired_after_two_reports() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    pair.reports = Some(250);
    pair.act(Action::Go);
    pair.run(400);
    pair.beside.act(Action::StopCue(pair.id("1")));
    pair.run(100);
    assert!(pair.beside.active().is_empty());
    pair.run(600);
    assert_eq!(pair.repaired(), [Repaired::Started]);
    pair.is_same();
    pair.beside.act(Action::StartCue(pair.id("2")));
    pair.run(700);
    assert_eq!(pair.repaired()[1..], [Repaired::Stopped]);
    pair.goes_on(500);
}

#[test]
fn a_pause_a_level_and_a_fader_that_went_missing_are_set_right_singly() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav"), sound("2", "len9000.wav")]);
    pair.reports = Some(250);
    pair.act(Action::Go);
    pair.run(500);
    let cue = pair.id("1");
    let now = pair.beside.now();
    pair.beside.runner.control(Control::Volume { cue, db: -20.0, fade: 0.0, relative: false }, now);
    pair.beside
        .runner
        .control(Control::BusLevel { bus: "main".into(), db: -9.0, fade: 0.0, relative: false }, now);
    pair.beside.act(Action::PlayheadPrev);
    pair.run(700);
    let mut repaired = pair.repaired();
    repaired.sort_by_key(|what| format!("{what:?}"));
    assert_eq!(repaired, [Repaired::Bus, Repaired::Level, Repaired::Playhead]);
    assert!(pair.compared.iter().all(|compared| !compared.whole));
    pair.is_same();
    pair.beside.act(Action::PauseCue(cue));
    pair.run(700);
    assert_eq!(pair.repaired().last(), Some(&Repaired::Moved));
    pair.goes_on(300);
}

#[test]
fn much_at_once_is_taken_on_as_a_whole() {
    let cues = (1..8).map(|i| sound(&i.to_string(), "len9000.wav")).collect();
    let mut pair = Pair::new(cues);
    pair.reports = Some(250);
    (0..6).for_each(|_| pair.act(Action::Go));
    pair.run(400);
    pair.beside.act(Action::StopAll);
    pair.run(800);
    assert!(pair.compared.iter().any(|compared| compared.whole));
    pair.is_same();
}

#[test]
fn it_is_only_judged_once_the_same_was_told() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav")]);
    pair.act(Action::Go);
    let (at, now) = (pair.lead.now(), pair.beside.now());
    let snapshot = pair.lead.runner.snapshot(at);
    assert!(!pair.beside.runner.compare(&snapshot, now - at, now).judged);
    pair.run(100);
    let now = pair.beside.now();
    assert!(pair.beside.runner.compare(&snapshot, now - at, now).judged);
}

#[test]
fn a_pause_just_before_the_end_leaves_the_same_on_both() {
    for left in [10, 20, 30] {
        let first = with_follow(sound("1", "len1000.wav"), FollowWhen::End);
        let mut pair = Pair::new(vec![first, sound("2", "len9000.wav")]);
        pair.reports = Some(250);
        pair.act(Action::Go);
        pair.run(1000 - left);
        pair.act(Action::PauseCue(pair.id("1")));
        pair.run(1000);
        pair.is_same();
    }
}

#[test]
fn a_state_that_is_there_already_changes_nothing() {
    let edges = |sound: &mut SoundCue| (sound.fade_in, sound.fade_out) = (1.0, 1.0);
    let mut pair = Pair::new(vec![
        with_sound(sound("1", "len3000.wav"), edges),
        vamped("2", "len3000.wav", &[(0.5, 1.0)], &[]),
        playlist("3", &["len500.wav", "len700.wav"], 0.3, true),
        with_follow(sound("4", "len2000.wav"), FollowWhen::AfterEnd { secs: 0.5 }),
        sound("5", "len900.wav"),
    ]);
    for _ in 0..4 {
        pair.act(Action::Go);
        pair.run(200);
    }
    for _ in 0..30 {
        let compared = pair.join();
        assert!(compared.repairs.is_empty(), "at {}: {compared:?}", pair.lead.ms);
        pair.run(170);
    }
}

/// The other had started what follows before the stop came.
#[test]
fn a_stop_just_before_the_end_ends_what_followed_there() {
    let first = with_follow(sound("1", "len1000.wav"), FollowWhen::End);
    let show = Show { cues: vec![first, sound("2", "len9000.wav")], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(0));
    pair.reports = Some(250);
    pair.act(Action::Go);
    pair.run(980);
    pair.way = Way::Constant(60);
    pair.act(Action::StopCue(pair.id("1")));
    pair.run(100);
    assert_eq!((pair.lead.active().len(), pair.beside.active().len()), (0, 1));
    pair.run(600);
    assert_eq!(pair.repaired(), [Repaired::Stopped]);
    pair.is_same();
}

/// Joined at any moment around its triggers, the second goes on with what they started and with those to come: none is
/// done twice or left out, also where it is told already but not heard yet.
#[test]
fn triggers_go_on_from_where_they_were_told() {
    let moments = (460..=560).step_by(10).chain((860..=960).step_by(10));
    for (joins, delay) in moments.flat_map(|joins| [(joins, 0), (joins, 10)]) {
        let hit = with_second(sound("2", "len600.wav"), SecondTrigger::Restart);
        let out = fade("3", Targets::Cues(vec![hit.id]), VolumeAction::FadeTo, Some(0.3));
        let marks =
            vec![triggers::starts(0.5, &hit), triggers::starts(0.7, &out), triggers::starts(0.9, &hit)];
        let music = with_sound(sound("1", "len2000.wav"), |sound| sound.marks = marks);
        let (hit, cues) = (hit.id, vec![sound("0", "len20000.wav"), music, hit, out]);
        // (Something plays on both already, so the engine's clock is known.)
        let mut pair = Pair::new(cues);
        pair.loads_at_once = true;
        pair.act(Action::Go);
        pair.run(200);
        pair.deaf = true;
        pair.act(Action::Go);
        pair.run(joins);
        let mut voices = [Vec::from_iter(pair.lead.runner.voice_of(hit)), Vec::new()];
        pair.join_after(delay);
        for step in 0..95 {
            for (voices, rig) in voices.iter_mut().zip([&pair.lead, &pair.beside]) {
                let voice = rig.runner.voice_of(hit);
                voices.extend(voice.filter(|voice| !voices.contains(voice)));
            }
            pair.run(10);
            // What a trigger has started is as far from its music here as there (but for one too near to be told in time).
            if step == 20 {
                let (at, now) = (pair.lead.now(), pair.beside.now());
                let snapshot = pair.lead.runner.snapshot(at);
                let offsets = pair.beside.runner.offsets_to(&snapshot, now - at, now);
                assert_eq!(offsets.len(), 3, "joined at {joins}");
                let apart = (offsets[1].secs - offsets[2].secs).abs();
                assert!(apart < 0.005, "joined at {joins}, {delay} later: {offsets:?}");
            }
        }
        let wanted = if joins < 890 { 2 } else { 1 };
        assert_eq!(voices.map(|voices| voices.len()), [wanted; 2], "joined at {joins}, {delay} later");
        pair.settle();
        pair.is_same();
    }
}

/// The second goes on with the own cues of triggers, whenever it joins, and does by itself what comes after.
#[test]
fn own_cues_of_triggers_go_on_whenever_joined() {
    for joins in (0..=800).step_by(80) {
        let group = group_of("3", GroupMode::All, vec![sound("4", "len600.wav")]);
        let mut music = sound("1", "len2000.wav");
        let out = fade("5", Targets::Cues(vec![music.id]), VolumeAction::FadeOut, Some(0.4));
        if let CueKind::Sound(s) = &mut music.kind {
            s.marks = vec![
                triggers::own::has(0.2, sound("2", "len900.wav")),
                triggers::own::has(0.5, group),
                triggers::own::has(0.7, out),
            ];
        }
        let mut pair = Pair::new(vec![sound("0", "len20000.wav"), music]);
        pair.loads_at_once = true;
        pair.act(Action::Go);
        pair.run(200);
        pair.deaf = true;
        pair.act(Action::Go);
        pair.run(joins);
        pair.join_after(0);
        for _ in 0..12 {
            pair.run(50);
            pair.settle();
            pair.is_same();
        }
    }
}

/// Joined anywhere in a playlist that is shuffled anew for each pass, the second goes on with the triggers of the item that
/// plays, and counts the passes as the first.
#[test]
fn triggers_of_items_go_on_whenever_joined() {
    for joins in (0..=1500).step_by(70) {
        let mut hits = Vec::new();
        let mut list = playlist("1", &["len300.wav"; 3], 0.05, true);
        let CueKind::Playlist(items) = &mut list.kind else { unreachable!() };
        items.shuffle = Shuffle::PerPass;
        for (i, item) in items.items.iter_mut().enumerate() {
            let hit = with_second(sound(&format!("{}", 2 + i), "len400.wav"), SecondTrigger::Restart);
            let on = Passes::only([1 + i as u32, 3]);
            let wait = wait("w", 0.4);
            item.marks = vec![triggers::starts_on(0.1, hit.id, on), triggers::own::has(0.2, wait)];
            hits.push(hit);
        }
        let cues = [sound("0", "len20000.wav"), list].into_iter().chain(hits).collect();
        let mut pair = Pair::new(cues);
        pair.loads_at_once = true;
        pair.act(Action::Go);
        pair.run(200);
        pair.deaf = true;
        pair.act(Action::Go);
        pair.run(joins);
        pair.join_after(0);
        for _ in 0..30 {
            pair.run(70);
            pair.settle();
            pair.is_same();
        }
    }
}

/// Brought back to where the first is, a voice does not start again what it had come to already.
#[test]
fn a_voice_that_was_ahead_does_no_trigger_again() {
    let hit = with_second(sound("2", "len900.wav"), SecondTrigger::Stop);
    let music =
        with_sound(sound("1", "len2500.wav"), |sound| sound.marks = vec![triggers::starts(0.9, &hit)]);
    let one = music.id;
    let mut pair = Pair::new(vec![music, hit]);
    pair.loads_at_once = true;
    pair.act(Action::Go);
    pair.run(400);
    let now = pair.beside.now();
    pair.beside.runner.control(Control::Position { cue: one, to: PositionTo::Relative { secs: 0.2 } }, now);
    pair.reports = Some(250);
    let voice = pair.beside.runner.voice_of(one);
    pair.run(400);
    assert_eq!(pair.beside.active(), ["1", "2"]);
    assert_ne!(pair.beside.runner.voice_of(one), voice, "put right");
    // (Where it is told once more, it would stop what it has started.)
    pair.run(150);
    assert_eq!(pair.beside.active(), ["1", "2"]);
    pair.run(500);
    pair.is_same();
}

/// Since when each thing has been different.
#[derive(Default)]
pub(super) struct Unlike {
    since: std::collections::HashMap<String, u64>,
    /// What ran on the first, and when.
    before: VecDeque<(Instant, crate::mirror::Snapshot)>,
}

impl Unlike {
    /// Something has been different for longer than `ms`.
    pub(super) fn lasts(&mut self, pair: &mut Pair, ms: u64) -> bool {
        let (mut unlike, at) = (pair.unlike(), pair.lead.ms);
        // A circle of cues without waits may pause and resume a cue in turn, with each tick. Commands take their way, so the
        // other does just the same that much later, where the first does the opposite: that is no difference.
        if let Way::Constant(way) = pair.way {
            self.before.push_back((pair.lead.now(), sent(&pair.lead.runner.snapshot(pair.lead.now()))));
            while self.before.len() > way as usize / 10 + 1 {
                self.before.pop_front();
            }
            if let Some((then, snapshot)) = self.before.front().filter(|_| !unlike.is_empty()) {
                let (now, late) = (pair.beside.now(), pair.lead.now() - *then);
                let lately = pair.beside.runner.unlike(snapshot, now - *then, now);
                unlike.retain(|what| late.as_millis() < u128::from(way) || lately.contains(what));
            }
        }
        self.since.retain(|what, _| unlike.contains(what));
        unlike.into_iter().any(|what| at - *self.since.entry(what).or_insert(at) > ms)
    }
}

/// What the first of random shows is like when another joins at any time: both go on alike.
fn joins_anywhere(seed: u64, effects: bool) -> Result<usize, String> {
    let mut dice = cue_storm::Dice::new(seed);
    let (mut pair, mut shows) = (anything::pair(seed, &mut dice, Way::Constant(30), effects), Vec::new());
    pair.deaf = true;
    for _ in 0..5 + dice.roll(25) {
        anything::act(&mut pair, &mut dice, &mut shows);
        pair.run(10 * dice.roll(60) as u64);
    }
    // (It has the show as it is by then.)
    pair.beside.runner.set_show(pair.lead.runner.show().clone());
    let compared = pair.join();
    pair.read();
    pair.reports = Some(250);
    let mut unlike = Unlike::default();
    for _ in 0..200 {
        pair.run(10);
        if unlike.lasts(&mut pair, anything::REPAIRED) {
            let (lead, beside) = (view(&pair.lead), view(&pair.beside));
            let unlike = pair.unlike();
            return Err(format!(
                "{seed} at {}: {unlike:#?}\n{compared:?}\n{lead:?}\n{beside:?}",
                pair.lead.ms
            ));
        }
    }
    let repairs = pair.repaired();
    Ok(repairs.len())
}

fn all_join(seeds: std::ops::Range<u64>, effects: bool) {
    let count = seeds.end - seeds.start;
    let (mut repaired, mut wrong) = (0, Vec::new());
    for seed in seeds {
        match joins_anywhere(seed, effects) {
            Ok(repairs) => repaired += u64::from(repairs > 0),
            Err(why) => wrong.push(why),
        }
    }
    println!("{repaired} repaired once joined, {} wrong, of {count}", wrong.len());
    assert!(wrong.is_empty(), "{} of {count}:\n{}", wrong.len(), wrong.join("\n\n"));
    // (What was just moved there, or done while a file was still being read.)
    assert!(repaired * 20 <= count, "{repaired} of {count}");
}

#[test]
fn one_joins_random_shows_anywhere() {
    all_join(0..60, false);
    all_join(0..20, true);
}

#[test]
#[ignore = "takes minutes"]
fn one_joins_many_random_shows_anywhere() {
    all_join(1000..3000, false);
}

#[test]
#[ignore = "takes minutes"]
fn one_joins_many_random_shows_with_effects_anywhere() {
    all_join(1000..1500, true);
}

/// Puts absurd numbers into some of the floats of a packed snapshot, and other bytes in some places.
fn broken(packed: &[u8], dice: &mut cue_storm::Dice) -> Vec<u8> {
    let absurd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300, 1e9, -1e-300, 0.0, -1.0, 40.0];
    let mut packed = packed.to_vec();
    let sparse = 1 + dice.roll(20);
    for i in 0..packed.len().saturating_sub(9) {
        // The marks of a double, a single, and larger whole numbers.
        match packed[i] {
            0xcb if dice.one_in(sparse) => {
                packed[i + 1..i + 9].copy_from_slice(&dice.pick(&absurd).to_be_bytes());
            }
            0xca if dice.one_in(sparse) => {
                packed[i + 1..i + 5].copy_from_slice(&(dice.pick(&absurd) as f32).to_be_bytes());
            }
            0xcf if dice.one_in(sparse) => packed[i + 1..i + 9].fill(dice.pick(&[0xff, 0x7f, 0])),
            0xce if dice.one_in(sparse) => packed[i + 1..i + 5].fill(dice.pick(&[0xff, 0x7f, 0])),
            // (Counts, and lists that begin at another number.)
            0..=9 if dice.one_in(40 * sparse) => packed[i] = dice.roll(128) as u8,
            _ => {}
        }
    }
    packed
}

/// Takes on and compares broken states, also of another show: nothing panics or hangs, and nothing is louder than the show
/// may set it.
fn survives(seed: u64) -> bool {
    let mut dice = cue_storm::Dice::new(seed);
    let effects = dice.one_in(3);
    let (mut pair, mut shows) = (anything::pair(seed, &mut dice, Way::Constant(0), effects), Vec::new());
    for _ in 0..dice.roll(20) {
        anything::act(&mut pair, &mut dice, &mut shows);
        pair.run(10 * dice.roll(40) as u64);
    }
    let packed = rmp_serde::to_vec_named(&pair.lead.runner.snapshot(pair.lead.now())).unwrap();
    let mut rig = if dice.one_in(4) {
        anything::pair(seed + 1, &mut dice, Way::Constant(0), effects).beside
    } else {
        pair.beside
    };
    let mut read = false;
    let limits = rig.runner.show().level_limits;
    let most = jq_engine::db_to_gain(limits.max_db as f32);
    for round in 0..4 {
        let Ok(snapshot) = rmp_serde::from_slice::<RunnerSnapshot>(&broken(&packed, &mut dice)) else {
            continue;
        };
        read = true;
        let age = dice.pick(&[Duration::ZERO, Duration::from_millis(30), Duration::MAX]);
        let now = rig.now();
        let _ = if round % 2 == 0 {
            rig.runner.take_over_state(&snapshot, age, now)
        } else {
            rig.runner.compare(&snapshot, age, now)
        };
        for _ in 0..30 {
            let peak = rig.render(10).into_iter().fold(0.0_f32, |peak, sample| {
                assert!(sample.is_finite(), "{seed}");
                peak.max(sample.abs())
            });
            let state = rig.runner.state(rig.now());
            for cue in &state.active {
                assert!(cue.level_db <= limits.max_db as f32 + 0.1, "{seed}: {} dB", cue.level_db);
            }
            if !effects {
                // (Sends and faders have limits of their own above that.)
                let sounding = (state.active.len() + 4) as f32;
                assert!(peak <= sounding * 0.5 * most * jq_engine::db_to_gain(30.0), "{seed}: {peak}");
            }
        }
        assert!(rig.runner.known_drift().is_finite(), "{seed}");
        rig.act(Action::Go);
    }
    read
}

#[test]
fn broken_states_do_no_harm() {
    let read = (0..200).filter(|seed| survives(*seed)).count();
    assert!(read > 100, "{read}");
}

/// Reads commands with absurd numbers, some of another show: nothing panics or hangs, or takes memory without end.
fn obeys_broken(seed: u64) -> usize {
    let mut dice = cue_storm::Dice::new(seed);
    let (mut pair, mut shows) = (anything::pair(seed, &mut dice, Way::Constant(0), false), Vec::new());
    for _ in 0..30 {
        anything::act(&mut pair, &mut dice, &mut shows);
        pair.run(10 * dice.roll(20) as u64);
    }
    let mut rig = pair.beside;
    let mut read = 0;
    for told in &pair.told {
        let packed = broken(&rmp_serde::to_vec_named(told).unwrap(), &mut dice);
        let Ok(told) = rmp_serde::from_slice::<Told>(&packed) else { continue };
        read += 1;
        let now = rig.now();
        let _ = rig.runner.obey(&told, now);
        let samples = rig.render(10);
        assert!(samples.iter().all(|sample| sample.is_finite()), "{seed}: {told:?}");
        rig.runner.state(rig.now());
        rig.runner.snapshot(rig.now());
    }
    rig.act(Action::Go);
    rig.run(100);
    read
}

#[test]
fn broken_commands_do_no_harm() {
    let read: usize = (0..100).map(obeys_broken).sum();
    assert!(read > 1000, "{read}");
}

/// `did` as the next command.
pub(super) fn told_next(rig: &Rig, did: Did) -> Told {
    let number = rig.runner.told_number() + 1;
    Told { number, at: Duration::ZERO, did, go: None, choices: Vec::new(), playhead: None }
}

#[test]
fn orders_from_an_absurd_step_or_for_absurd_starts_are_not_kept() {
    let mut rig = Rig::new(vec![shuffled(Shuffle::PerPass, true)]);
    let cue = rig.runner.show().cues[0].id;
    let drawn = |start, count, from| Did::Drawn { cue, start, count, per_pass: true, from, files: vec![0] };
    for did in [drawn(1, 3, 1 << 40), drawn(1, 1 << 40, 0), drawn(u64::MAX, 3, 0)] {
        let (told, now) = (told_next(&rig, did), rig.now());
        assert_eq!(rig.runner.obey(&told, now), Err(Missed::Gone));
    }
    for start in 1..10_000 {
        let (told, now) = (told_next(&rig, drawn(start, 3, 0)), rig.now());
        let _ = rig.runner.obey(&told, now);
    }
    assert!(rig.runner.orders_kept() <= 64, "{}", rig.runner.orders_kept());
}

#[test]
fn a_place_that_is_no_number_does_not_count_for_the_clocks() {
    let mut pair = Pair::new(vec![sound("1", "len9000.wav")]);
    pair.act(Action::Go);
    pair.run(1000);
    let now = pair.beside.now();
    let mut theirs = pair.lead.runner.snapshot(pair.lead.now());
    for absurd in [f64::NAN, f64::INFINITY] {
        theirs.voices[0].at.secs = absurd;
        pair.beside.runner.compare(&theirs, Duration::ZERO, now);
    }
    let id = pair.id("1");
    let offset = |secs| crate::mirror::Offset { cue: id, step: None, secs, steady: true, paused: false };
    for _ in 0..30 {
        pair.beside.run(200);
        let now = pair.beside.now();
        pair.beside.runner.follow(&[offset(f64::NAN)], now);
        assert!(pair.beside.runner.known_drift().is_finite());
    }
    assert_eq!(pair.beside.active(), ["1"]);
}

/// Prints its size and what it takes, which is done some times a second on the thread of the show.
#[test]
fn a_state_of_many_cues_is_small() {
    let cues = (0..50).map(|i| with_sound(sound(&i.to_string(), "len9000.wav"), |sound| sound.fade_in = 2.0));
    let mut pair = Pair::new(cues.collect());
    for _ in 0..50 {
        pair.act(Action::Go);
    }
    pair.run(500);
    assert_eq!(pair.lead.active().len(), 50);
    let now = pair.lead.now();
    let timed = |what: &str, mut run: Box<dyn FnMut() + '_>| {
        let start = Instant::now();
        (0..100).for_each(|_| run());
        println!("{what}: {:?}", start.elapsed() / 100);
    };
    let snapshot = pair.lead.runner.snapshot(now);
    let packed = rmp_serde::to_vec_named(&snapshot).unwrap();
    println!("{} bytes", packed.len());
    timed("made", Box::new(|| drop(pair.lead.runner.snapshot(now))));
    timed("packed", Box::new(|| drop(rmp_serde::to_vec_named(&snapshot).unwrap())));
    let beside = pair.beside.now();
    timed("compared", Box::new(|| drop(pair.beside.runner.compare(&snapshot, beside - now, beside))));
    assert!(packed.len() < 64 * 1024, "{}", packed.len());
}
