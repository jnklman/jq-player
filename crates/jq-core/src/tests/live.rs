//! Live cues through the real mixer: what a capture would deliver is pushed into the engine's input queues here, as the
//! session does for the runner's routes ([`Runner::input_routes`]).

use std::collections::HashMap;

use jq_engine::{InputSettings, InputWriter, input_queue};

use super::*;

/// Frames a capture delivers at once, and the rig renders.
const PACKET: usize = 10;

struct Line {
    input: String,
    engine: InputEngine,
    writer: InputWriter,
}

/// A rig with a second bus "aux" on channels 3/4 and the inputs "mic" and "line", both assigned.
struct Live {
    rig: Rig,
    lines: HashMap<u64, Line>,
    /// What each input delivers; nothing (not even silence) if it is not listed.
    plays: HashMap<&'static str, f32>,
}

impl std::ops::Deref for Live {
    type Target = Rig;
    fn deref(&self) -> &Rig {
        &self.rig
    }
}

impl std::ops::DerefMut for Live {
    fn deref_mut(&mut self) -> &mut Rig {
        &mut self.rig
    }
}

fn device(name: &str) -> InputPatch {
    InputPatch::new(InputSource::Device { host: None, device: Some(name.into()), channels: vec![1] })
}

fn patches(inputs: &[&str]) -> InputPatches {
    inputs.iter().map(|&input| (input.to_owned(), device(input))).collect()
}

impl Live {
    fn new(cues: Vec<Cue>) -> Self {
        let inputs = vec![Input::new("mic", "Lectern"), Input::new("line", "Player")];
        Self::of(Show {
            cues,
            inputs,
            busses: vec![Bus::new(Bus::MAIN, "Main"), Bus::new("aux", "Aux")],
            ..Show::default()
        })
    }

    fn of(show: Show) -> Self {
        let config = EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) };
        let (ctl, mixer) = engine(config);
        let loader = Arc::new(FakeLoader::default());
        let mut settings = LocalSettings {
            go_lockout: 0.0,
            input_routing: patches(&["mic", "line"]),
            ..LocalSettings::default()
        };
        settings.set_pair(Bus::MAIN, 1);
        settings.set_pair("aux", 3);
        let runner = Runner::new(show, PathBuf::from("media"), settings, ctl, loader.clone());
        let rig = Rig { runner, mixer, loader, t0: Instant::now(), ms: 0 };
        let mut live =
            Self { rig, lines: HashMap::new(), plays: HashMap::from([("mic", 0.5), ("line", 0.25)]) };
        // Long enough for the queues to fill.
        live.run(50);
        live
    }

    /// Serves the routes as the session does.
    fn serve(&mut self) {
        let routes: Vec<InputRoute> = self.rig.runner.input_routes().cloned().collect();
        self.lines.retain(|id, _| routes.iter().any(|route| route.id == *id));
        for route in routes {
            if !self.lines.contains_key(&route.id) {
                let (writer, reader) = input_queue(InputSettings::new(RATE, PACKET));
                assert!(self.rig.runner.connect_input(route.id, reader));
                self.rig.runner.set_input_status(&route.input, InputStatus::Running);
                self.lines.insert(route.id, Line { input: route.input, engine: route.engine, writer });
            }
        }
    }

    /// Plays `ms` in 10 ms blocks; gives the last frame heard.
    fn run(&mut self, ms: u64) -> [f32; 4] {
        let mut last = [0.0; 4];
        for _ in 0..ms / 10 {
            self.serve();
            for line in self.lines.values_mut() {
                if let Some(level) = self.plays.get(line.input.as_str()) {
                    line.writer.push(&[*level; 2 * PACKET]);
                }
            }
            let heard = self.rig.render(10);
            last.copy_from_slice(&heard[heard.len() - 4..]);
        }
        last
    }

    fn start(&mut self, number: &str) {
        let id = id_of(&self.rig, number);
        self.act(Action::StartCue(id));
    }

    fn stop(&mut self, number: &str) {
        let id = id_of(&self.rig, number);
        self.act(Action::StopCue(id));
    }

    fn notices(&mut self) -> Vec<Notice> {
        let mut notices = self.runner.take_notices();
        notices.retain(|notice| !matches!(notice, Notice::NotPreloaded { .. }));
        notices
    }

    fn state_of(&self, number: &str) -> ActiveState {
        active_state(self, number).expect("cue not active")
    }

    fn set_status(&mut self, input: &str, status: InputStatus) -> bool {
        self.runner.set_input_status(input, status)
    }

    fn patch(&mut self, inputs: InputPatches) {
        let settings = LocalSettings { input_routing: inputs, ..self.runner.settings().clone() };
        self.runner.set_settings(settings);
    }
}

fn live_with(number: &str, input: &str, change: impl FnOnce(&mut LiveCue)) -> Cue {
    let mut live = LiveCue::new(input);
    change(&mut live);
    control(number, CueKind::Live(live))
}

fn live(number: &str, input: &str) -> Cue {
    live_with(number, input, |_| {})
}

#[track_caller]
fn near(heard: f32, want: f32) {
    assert!((heard - want).abs() < 0.01, "{heard}, not {want}");
}

/// Of times, which are a block or two late.
#[track_caller]
fn about(secs: f64, want: f64) {
    assert!((secs - want).abs() < 0.031, "{secs}, not {want}");
}

#[track_caller]
fn heard(at: [f32; 4], main: f32, aux: f32) {
    let all = [main, main, aux, aux];
    assert!(at.iter().zip(all).all(|(heard, want)| (heard - want).abs() < 0.01), "{at:?}, not {all:?}");
}

#[test]
fn a_live_cue_sounds_on_its_busses_at_once_until_it_is_stopped() {
    let cue = live_with("1", "mic", |l| {
        l.volume_db = -6.0206;
        l.busses = vec![BusSend::new(Bus::MAIN), BusSend { bus: "aux".into(), level_db: -6.0206 }];
    });
    let mut rig = Live::new(vec![cue, live("2", "line")]);
    heard(rig.run(10), 0.0, 0.0);
    rig.act(Action::Go);
    heard(rig.run(20), 0.25, 0.125);
    let state = rig.state_of("1");
    assert_eq!((state.remaining, state.progress, state.progress_per_sec), (None, 1.0, 0.0));
    assert_eq!(state.live, Some(LiveState { dry: false }));
    rig.act(Action::Go);
    heard(rig.run(30_000), 0.5, 0.125);
    about(elapsed(&rig, "1"), 30.02);
    rig.stop("1");
    heard(rig.run(50), 0.25, 0.0);
    rig.act(Action::FadeAll);
    rig.run(20);
    assert!(rig.state_of("2").remaining.is_some(), "until the fade is over");
    rig.run(10_000);
    assert!(rig.active().is_empty());
    assert_eq!(rig.notices(), []);
}

#[test]
fn a_duration_ends_it_with_its_end_fade_and_starts_the_next_cue() {
    let timed = || {
        live_with("1", "mic", |l| {
            (l.duration, l.fade_in, l.fade_out, l.end_fade) = (Some(1.0), 0.2, 0.4, true);
            l.curves = FadeCurves::both(FadeCurve::LINEAR);
        })
    };
    let mut rig = Live::new(vec![with_follow(timed(), FollowWhen::End), live("2", "line")]);
    rig.act(Action::Go);
    near(rig.run(100)[0], 0.25);
    near(rig.run(200)[0], 0.5);
    let state = rig.state_of("1");
    about(state.remaining.unwrap(), 0.7);
    about(state.progress.into(), 0.3);
    near(rig.run(500)[0], 0.25);
    near(rig.run(250)[0], 0.25);
    assert_eq!(rig.active(), ["2"]);

    for (at, before) in [
        (FollowWhen::AfterFadeIn, 200),
        (FollowWhen::BeforeEnd { secs: 0.3 }, 700),
        (FollowWhen::BeforeFadeOut, 600),
        (FollowWhen::After { secs: 0.5 }, 500),
        (FollowWhen::AfterEnd { secs: 0.1 }, 1100),
    ] {
        let mut rig = Live::new(vec![with_follow(timed(), at), live("2", "line")]);
        rig.act(Action::Go);
        rig.run(before - 40);
        assert!(!rig.active().contains(&"2".to_owned()), "{at:?} too early");
        rig.run(90);
        assert!(rig.active().contains(&"2".to_owned()), "{at:?} too late");
    }
}

/// What would need an end never comes; the rest does.
#[test]
fn without_a_duration_nothing_follows_its_end() {
    for at in [FollowWhen::End, FollowWhen::BeforeEnd { secs: 0.3 }, FollowWhen::BeforeFadeOut] {
        let mut rig = Live::new(vec![with_follow(live("1", "mic"), at), live("2", "line")]);
        rig.act(Action::Go);
        rig.run(2000);
        assert!(rig.active().contains(&"1".to_owned()), "{at:?}");
        assert!(rig.runner.state(rig.now()).following.iter().all(|f| f.remaining.is_none()), "{at:?}");
    }
}

#[test]
fn a_pause_holds_the_time_and_comes_back_live() {
    let mut rig = Live::new(vec![live_with("1", "mic", |l| l.duration = Some(2.0))]);
    rig.act(Action::Go);
    rig.run(500);
    let id = id_of(&rig, "1");
    rig.act(Action::PauseCue(id));
    near(rig.run(100)[0], 0.0);
    rig.plays.insert("mic", 0.2);
    rig.run(3000);
    about(elapsed(&rig, "1"), 0.5);
    rig.act(Action::ResumeCue(id));
    near(rig.run(50)[0], 0.2);
    rig.run(1400);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert!(rig.active().is_empty());
}

#[test]
fn edits_apply_while_it_runs_but_the_input_with_the_next_go() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    rig.act(Action::Go);
    rig.run(50);
    let mut show = rig.runner.show().clone();
    if let CueKind::Live(l) = &mut show.cues[0].kind {
        (l.volume_db, l.input) = (-6.0206, "line".into());
        l.busses = vec![BusSend::new("aux")];
    }
    rig.runner.set_show(show);
    heard(rig.run(100), 0.0, 0.25);
    assert_eq!(rig.runner.input_routes().count(), 2, "the one that plays is kept");
    // Also once the show has it no more.
    let mut show = rig.runner.show().clone();
    show.inputs.remove(0);
    rig.runner.set_show(show);
    heard(rig.run(100), 0.0, 0.25);
    rig.act(Action::StopAll);
    rig.run(50);
    let inputs: Vec<_> = rig.runner.input_routes().map(|route| route.input.clone()).collect();
    assert_eq!(inputs, ["line"]);
    rig.start("1");
    heard(rig.run(50), 0.0, 0.125);
    assert_eq!(rig.notices(), []);
}

#[test]
fn volume_and_pan_cues_act_on_it_and_rate_and_position_cues_do_not() {
    let cue = live_with("1", "mic", |l| {
        l.busses = vec![BusSend::new(Bus::MAIN), BusSend::new("aux")];
        l.duration = Some(20.0);
    });
    let id = cue.id;
    let targets = || Targets::Cues(vec![id]);
    let mut to = fade("2", targets(), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut to.kind {
        (f.volume_db, f.sends) = (Some(-6.0206), vec![BusSend { bus: "aux".into(), level_db: -6.0206 }]);
    }
    let pan =
        PanCue { targets: targets(), pan: 1.0, relative: false, duration: 0.0, curve: FadeCurve::LINEAR };
    let rate = RateCue {
        targets: targets(),
        rate: Some(200.0),
        transpose: Some(3.0),
        relative: false,
        duration: 0.0,
        curve: FadeCurve::LINEAR,
    };
    let to_there = PositionTo::Relative { secs: 5.0 };
    let position = PositionCue { targets: targets(), to: to_there, crossfade_ms: 20.0 };
    let mut rig = Live::new(vec![
        cue,
        to,
        control("3", CueKind::Rate(rate)),
        control("4", CueKind::Position(position)),
        exit_loop("5", id, ExitMode::Immediate),
        control("6", CueKind::Pan(pan)),
        fade("7", targets(), VolumeAction::FadeOut, Some(0.1)),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    heard(rig.run(200), 0.25, 0.125);
    for _ in 0..3 {
        rig.act(Action::Go);
    }
    heard(rig.run(100), 0.25, 0.125);
    about(elapsed(&rig, "1"), 0.35);
    about(rig.state_of("1").remaining.unwrap(), 19.65);
    assert_eq!(rig.notices(), []);
    rig.act(Action::Go);
    let at = rig.run(100);
    assert!(at[0] < 0.01 && at[1] > 0.2, "{at:?}");
    rig.act(Action::Go);
    rig.run(200);
    assert!(rig.active().is_empty());
}

/// Jumps move the time of one with a duration; one without has nowhere to go.
#[test]
fn rehearsal_jumps_move_only_the_time() {
    let mut rig = Live::new(vec![live_with("1", "mic", |l| l.duration = Some(60.0)), live("2", "line")]);
    rig.start("1");
    rig.start("2");
    rig.run(100);
    for number in ["1", "2"] {
        let id = id_of(&rig, number);
        rig.act(Action::JumpEnd(id));
    }
    heard(rig.run(100), 0.75, 0.0);
    let left = rig.state_of("1").remaining.unwrap();
    assert!((left - (rig.runner.settings().jump_end - 0.1)).abs() < 0.03, "{left}");
    about(elapsed(&rig, "2"), 0.2);
}

#[test]
fn it_ducks_by_its_level_and_is_ducked() {
    let key = DuckKey {
        threshold_db: -20.0,
        hysteresis_db: 2.0,
        attack: 0.05,
        hold: 0.1,
        release: 0.2,
        low_cut: false,
    };
    let ducks = OthersEffect { duck_db: -12.0, key: Some(key), ..effect(OthersAction::Duck, 0.05) };
    let mut rig = Live::new(vec![
        sound("1", "len60000.wav"),
        with_others(live("2", "mic"), ducks),
        with_others(live("3", "line"), OthersEffect { duck_db: -6.0, ..effect(OthersAction::Duck, 0.05) }),
        live("4", "line"),
    ]);
    rig.plays.insert("mic", 0.0);
    rig.start("1");
    rig.start("2");
    rig.run(1000);
    near(level_of(&rig, "1"), 0.0);
    rig.plays.insert("mic", 0.5);
    rig.run(500);
    assert_eq!(level_of(&rig, "1").round(), -12.0);
    rig.plays.insert("mic", 0.0);
    rig.run(1000);
    near(level_of(&rig, "1"), 0.0);
    rig.start("4");
    rig.start("3");
    rig.run(300);
    let levels = ["1", "2", "4"].map(|number| level_of(&rig, number).round());
    assert_eq!(levels, [-6.0, 0.0, -6.0], "but what ducks only while it sounds goes first");
    rig.stop("3");
    rig.run(300);
    near(level_of(&rig, "4"), 0.0);
}

#[test]
fn the_exclusive_mode_and_an_effect_of_its_own_count_for_it() {
    let mut rig = Live::new(vec![live("1", "mic"), live("2", "line"), sound("3", "len20000.wav")]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    near(rig.run(200)[0], 0.25);
    assert_eq!(rig.active(), ["2"]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["3"]);

    let fades = with_others(live("2", "mic"), effect(OthersAction::FadeOut, 0.1));
    let mut rig = Live::new(vec![live("1", "line"), fades]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    near(rig.run(200)[0], 0.5);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn groups_and_links_take_it_as_any_other() {
    let timed = |number, input| live_with(number, input, |l| l.duration = Some(0.3));
    let mut rig = Live::new(vec![
        with_follow(
            group_of("1", GroupMode::All, vec![timed("1a", "mic"), timed("1b", "line")]),
            FollowWhen::End,
        ),
        live("2", "line"),
    ]);
    rig.act(Action::Go);
    near(rig.run(100)[0], 0.75);
    near(rig.run(300)[0], 0.25);
    assert_eq!(rig.active(), ["2"]);

    let link = Some(LinkId::new());
    let mut cues = vec![live("1", "mic"), live("2", "mic")];
    cues.iter_mut().for_each(|cue| cue.link = link);
    let mut rig = Live::new(cues);
    rig.start("2");
    rig.run(50);
    let mut edited = rig.runner.show().cues[0].clone();
    if let CueKind::Live(l) = &mut edited.kind {
        l.volume_db = -6.0206;
    }
    assert!(rig.runner.live_edit(edited));
    near(rig.run(100)[0], 0.25);
}

/// Push to talk.
#[test]
fn a_button_held_lets_it_be_heard_only_so_long() {
    let mut cue = live("1", "mic");
    (cue.release_trigger, cue.second_trigger) = (true, SecondTrigger::Stop);
    let id = cue.id;
    let mut rig = Live::new(vec![cue]);
    for _ in 0..3 {
        rig.act(Action::StartCue(id));
        near(rig.run(100)[0], 0.5);
        rig.act(Action::ReleaseCue(id));
        near(rig.run(100)[0], 0.0);
        assert!(rig.active().is_empty());
    }
}

#[test]
fn a_load_moves_only_its_time() {
    let cues = || vec![live_with("1", "mic", |l| l.duration = Some(2.0)), live("2", "line")];
    let mut rig = Live::new(cues());
    load_at(&mut rig, "1", 0.5, false);
    let state = rig.state_of("1");
    assert!(state.paused && (state.elapsed - 0.5).abs() < 0.02, "{state:?}");
    near(rig.run(300)[0], 0.0);
    rig.act(Action::Go);
    near(rig.run(100)[0], 0.5);
    let left = rig.state_of("1").remaining.unwrap();
    assert!((left - 1.4).abs() < 0.03, "{left}");

    let mut rig = Live::new(cues());
    load_at(&mut rig, "2", 1000.0, true);
    near(rig.run(100)[0], 0.25);
    assert!((elapsed(&rig, "2") - 1000.1).abs() < 0.05);
    assert_eq!(rig.state_of("2").remaining, None);

    // Over by then: only what follows it.
    let mut first = cues();
    first[0].follow = Follow::new(FollowWhen::End);
    let mut rig = Live::new(first);
    load_at(&mut rig, "1", 5.0, true);
    near(rig.run(100)[0], 0.25);
    assert_eq!(rig.active(), ["2"]);
    assert!((elapsed(&rig, "2") - 3.1).abs() < 0.05);
    assert_eq!(rig.notices(), []);
}

#[test]
fn a_start_cue_starts_it_as_if_it_had_run_for_a_while() {
    let cue = live_with("1", "mic", |l| l.duration = Some(2.0));
    let start = |number, id, secs| {
        let targets = Targets::Cues(vec![id]);
        let start = StartStopCue { from: Some(secs), ..StartStopCue::new(targets, StartStopAction::Start) };
        control(number, CueKind::StartStop(start))
    };
    let id = cue.id;
    let mut rig = Live::new(vec![cue, start("2", id, 1.5), start("3", id, 5.0)]);
    rig.start("2");
    near(rig.run(100)[0], 0.5);
    assert!((rig.state_of("1").remaining.unwrap() - 0.4).abs() < 0.03);
    rig.run(500);
    assert!(rig.active().is_empty());
    rig.start("3");
    rig.run(50);
    assert!(rig.active().is_empty(), "over by then");
}

fn dry(cue: &str, others: usize, input: &str, why: InputProblem) -> Notice {
    let cue = CueName { number: cue.into(), title: String::new(), trigger_of: None };
    Notice::LiveSilent { cue, others, input: input.into(), why }
}

/// The notices with cues named by their number only.
fn plain(notices: Vec<Notice>) -> Vec<Notice> {
    let plain = |notice| match notice {
        Notice::LiveSilent { cue, others, input, why } => dry(&cue.number, others, &input, why),
        notice => notice,
    };
    notices.into_iter().map(plain).collect()
}

#[test]
fn without_its_input_it_runs_in_silence_and_says_so_once() {
    let timed =
        |number, input| with_follow(live_with(number, input, |l| l.duration = Some(0.2)), FollowWhen::End);
    let mut rig =
        Live::new(vec![timed("1", "gone"), timed("2", "line"), live("3", "mic"), live("4", "line")]);
    rig.patch(patches(&["mic"]));
    rig.run(50);
    assert_eq!(rig.runner.input_problem("gone"), Some(InputProblem::NotInShow));
    assert_eq!(rig.runner.input_problem("line"), Some(InputProblem::NotAssigned));
    assert_eq!(rig.runner.input_problem("mic"), None);
    rig.act(Action::Go);
    near(rig.run(100)[0], 0.0);
    assert_eq!(rig.state_of("1").live, Some(LiveState { dry: true }));
    near(rig.run(500)[0], 0.5);
    assert_eq!(rig.active(), ["3"], "the sequence went on");
    assert_eq!(
        plain(rig.notices()),
        [dry("1", 0, "gone", InputProblem::NotInShow), dry("2", 0, "Player", InputProblem::NotAssigned)]
    );
    // Assigned while it runs, it is heard, and that is told.
    rig.start("4");
    rig.run(1000);
    assert_eq!(plain(rig.notices()), [dry("4", 0, "Player", InputProblem::NotAssigned)]);
    rig.patch(patches(&["mic", "line"]));
    near(rig.run(3000)[0], 0.75);
    assert_eq!(rig.notices(), [Notice::InputBack { input: "Player".into() }]);
    assert_eq!(rig.state_of("4").live, Some(LiveState { dry: false }));
}

#[test]
fn cues_started_together_without_their_input_are_one_notice() {
    let group = group_of("1", GroupMode::All, vec![live("1a", "mic"), live("1b", "mic"), live("1c", "line")]);
    let mut rig = Live::new(vec![group]);
    let gone = InputStatus::NotFound("away".into());
    assert!(rig.set_status("mic", gone.clone()));
    assert!(!rig.set_status("mic", gone), "nothing new");
    rig.act(Action::Go);
    assert_eq!(plain(rig.notices()), [dry("1a", 1, "Lectern", InputProblem::NotFound("away".into()))]);
}

#[test]
fn an_input_that_drops_out_and_comes_back_is_told_without_a_flood() {
    let mut rig = Live::new(vec![live("1", "mic"), live("2", "mic")]);
    rig.set_status("mic", InputStatus::Failed("unplugged".into()));
    rig.run(1000);
    assert_eq!(rig.notices(), [], "no cue plays it");
    rig.set_status("mic", InputStatus::Running);
    rig.start("1");
    rig.start("2");
    rig.run(1000);
    let lost = |why| Notice::InputLost { input: "Lectern".into(), why };
    let back = || Notice::InputBack { input: "Lectern".into() };
    rig.set_status("mic", InputStatus::Failed("unplugged".into()));
    rig.run(1000);
    assert_eq!(rig.notices(), [lost(InputProblem::Failed("unplugged".into()))]);
    // The attempts to get it back, each with a reason of its own.
    for attempt in 0..5 {
        rig.set_status("mic", InputStatus::Opening);
        rig.run(1000);
        rig.set_status("mic", InputStatus::Failed(format!("attempt {attempt}").into()));
        rig.run(3000);
    }
    assert_eq!(rig.notices(), []);
    rig.set_status("mic", InputStatus::Running);
    rig.run(3000);
    assert_eq!(rig.notices(), [back()]);
    // Nothing comes, though the device says it runs.
    rig.plays.remove("mic");
    rig.run(4000);
    assert_eq!(rig.notices(), [lost(InputProblem::NoSignal)]);
    assert_eq!(rig.state_of("1").live, Some(LiveState { dry: true }));
    rig.plays.insert("mic", 0.5);
    rig.run(4000);
    assert_eq!(rig.notices(), [back()]);
    // Away and back all the time: seldom told.
    for _ in 0..50 {
        rig.set_status("mic", InputStatus::Failed("unplugged".into()));
        rig.run(100);
        rig.set_status("mic", InputStatus::Running);
        rig.run(100);
    }
    assert_eq!(rig.notices(), []);
    // A mute key is told once, however often it is used.
    for _ in 0..5 {
        rig.set_status("mic", InputStatus::Silent);
        rig.run(3000);
        rig.set_status("mic", InputStatus::Running);
        rig.run(3000);
    }
    assert_eq!(rig.notices(), [lost(InputProblem::Silent)]);
}

/// A program that plays nothing at the moment is no problem of its cues, a silent device is; a cue that runs with it has
/// no signal, and that is told.
#[test]
fn a_silent_program_is_a_problem_only_of_a_running_cue() {
    let mut rig = Live::new(vec![live("1", "line")]);
    let mut patches = patches(&["mic", "line"]);
    let source = InputSource::Program { name: "player.exe".into(), take_over: false };
    patches.insert("line".into(), InputPatch::new(source));
    rig.patch(patches);
    rig.run(50);
    rig.set_status("line", InputStatus::Silent);
    assert_eq!(rig.runner.input_problem("line"), None);
    rig.start("1");
    rig.run(50);
    assert_eq!(rig.state_of("1").live, Some(LiveState { dry: true }));
    assert_eq!(plain(rig.notices()), [dry("1", 0, "Player", InputProblem::Silent)]);
    rig.set_status("line", InputStatus::NotFound("not running".into()));
    assert_eq!(rig.runner.input_problem("line"), Some(InputProblem::NotFound("not running".into())));
    // The same input as a device.
    rig.patch(self::patches(&["line"]));
    rig.run(50);
    rig.set_status("line", InputStatus::Silent);
    assert_eq!(rig.runner.input_problem("line"), Some(InputProblem::Silent));
}

/// It says more than that there is no signal, so it is told also after that; from then on neither is again.
#[test]
fn a_muted_program_is_told_as_that() {
    let mut rig = Live::new(vec![live("1", "line"), live("2", "line")]);
    let source = InputSource::Program { name: "player.exe".into(), take_over: false };
    rig.patch([("line".to_owned(), InputPatch::new(source))].into());
    rig.run(50);
    rig.set_status("line", InputStatus::Muted);
    assert_eq!(rig.runner.input_problem("line"), None, "no problem of a cue that does not run");
    rig.start("1");
    rig.run(3000);
    assert_eq!(rig.state_of("1").live, Some(LiveState { dry: true }));
    assert_eq!(plain(rig.notices()), [dry("1", 0, "Player", InputProblem::Muted)]);
    for status in [InputStatus::Running, InputStatus::Silent, InputStatus::Running, InputStatus::Muted] {
        rig.set_status("line", status);
        rig.run(3000);
    }
    assert_eq!(rig.notices(), []);
    rig.stop("1");
    rig.run(100);
    rig.set_status("line", InputStatus::Silent);
    rig.start("2");
    rig.run(3000);
    rig.set_status("line", InputStatus::Muted);
    rig.run(3000);
    let muted = Notice::InputLost { input: "Player".into(), why: InputProblem::Muted };
    assert_eq!(plain(rig.notices()), [dry("2", 0, "Player", InputProblem::Silent), muted]);
}

#[test]
fn an_input_heard_twice_is_told_once_while_cues_play_it() {
    let mut rig = Live::new(vec![live("1", "line"), live("2", "line"), live("3", "mic")]);
    let doubled = || Notice::InputDoubled { input: "Player".into() };
    rig.runner.set_input_doubled("line", true);
    rig.start("3");
    rig.run(1000);
    assert_eq!(rig.notices(), [], "no cue plays it");
    assert_eq!(rig.runner.input_problem("line"), None);
    rig.start("1");
    rig.run(20);
    assert_eq!(rig.notices(), [doubled()]);
    // The program pauses and goes on, and another cue joins in.
    for on in [false, true, false, true] {
        rig.runner.set_input_doubled("line", on);
        rig.run(1000);
    }
    rig.start("2");
    rig.run(1000);
    assert_eq!(rig.notices(), []);
    rig.act(Action::StopAll);
    rig.run(100);
    // While it runs; a paused cue is not heard.
    rig.runner.set_input_doubled("line", false);
    rig.start("1");
    rig.run(100);
    let id = id_of(&rig, "1");
    rig.act(Action::PauseCue(id));
    rig.runner.set_input_doubled("line", true);
    rig.run(1000);
    assert_eq!(rig.notices(), []);
    rig.act(Action::ResumeCue(id));
    rig.run(20);
    assert_eq!(rig.notices(), [doubled()]);
    // Another source is not known to be.
    rig.act(Action::StopAll);
    rig.run(100);
    rig.patch(patches(&["mic", "aux"]));
    rig.run(50);
    rig.patch(patches(&["mic", "line"]));
    rig.start("1");
    rig.run(1000);
    assert_eq!(rig.notices(), []);
}

/// The meters of what the engine takes in, whether or not a cue plays it.
#[test]
fn inputs_are_metered_behind_their_gain() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    let quieter = |gain_db| {
        let mut patches = patches(&["mic"]);
        patches.get_mut("mic").unwrap().gain_db = gain_db;
        patches
    };
    let level = |rig: &mut Live, id: &str| {
        let mut last = None;
        while rig.runner.has_meters() {
            let meters = rig.runner.take_meters();
            last = meters.iter().rfind(|m| m.of == MeterOf::Input(id.into())).map(|m| m.left).or(last);
        }
        last
    };
    rig.run(300);
    near(level(&mut rig, "mic").unwrap(), 0.5);
    assert_eq!(level(&mut rig, "line"), None, "no cue uses it");
    rig.patch(quieter(-6.0206));
    let routes = rig.lines.len();
    rig.run(500);
    level(&mut rig, "mic");
    rig.run(500);
    near(level(&mut rig, "mic").unwrap(), 0.25);
    assert_eq!(rig.lines.len(), routes, "a gain opens nothing anew");
    rig.start("1");
    near(rig.run(50)[0], 0.25);
    rig.patch(InputPatches::new());
    rig.run(500);
    assert_eq!(level(&mut rig, "mic"), Some(0.0));
}

/// The settings dialog hears what it has before it is applied.
#[test]
fn inputs_tried_are_taken_in_and_go_again() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    let before: Vec<u64> = rig.runner.input_routes().map(|route| route.id).collect();
    let mut tried = patches(&["mic", "line"]);
    tried.insert("mic".into(), device("other"));
    rig.runner.hear_inputs(Some(tried));
    rig.run(50);
    let routes: Vec<InputRoute> = rig.runner.input_routes().cloned().collect();
    assert_eq!(routes.len(), 2);
    assert!(routes.iter().all(|route| !before.contains(&route.id)), "another source is another route");
    assert_eq!(routes.iter().find(|route| route.input == "mic").unwrap().source, device("other").source);
    rig.runner.hear_inputs(None);
    rig.run(50);
    let routes: Vec<InputRoute> = rig.runner.input_routes().cloned().collect();
    assert_eq!((routes.len(), &routes[0].source), (1, &device("mic").source));
    rig.start("1");
    near(rig.run(100)[0], 0.5);
}

/// A slot goes to another input only when the engine has let go of the first.
#[test]
fn slots_are_used_again_for_other_inputs() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    for round in 0..80 {
        let id = format!("in{round}");
        let mut show = rig.runner.show().clone();
        show.inputs = vec![Input::new(id.clone(), "In")];
        show.cues = vec![live("1", &id)];
        rig.runner.set_show(show);
        rig.patch(patches(&[&id]));
        rig.run(30);
        assert_eq!(rig.lines.values().map(|line| &line.input).collect::<Vec<_>>(), [&id]);
        assert_eq!(rig.runner.input_problem(&id), None);
    }
    rig.plays.insert("in79", 0.5);
    rig.run(100);
    rig.start("1");
    near(rig.run(100)[0], 0.5);
}

#[test]
fn a_reader_for_a_route_that_is_gone_is_not_taken() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    let route = rig.runner.input_routes().next().unwrap().id;
    rig.patch(InputPatches::new());
    let (writer, reader) = input_queue(InputSettings::new(RATE, PACKET));
    assert!(!rig.runner.connect_input(route, reader));
    assert!(!writer.is_connected());
    assert!(!rig.set_status("mic", InputStatus::Running), "nor what is said of it");
}

/// Another audio device: new routes to its engine, and what is known of the inputs goes on.
#[test]
fn a_new_engine_gets_routes_of_its_own() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    rig.set_status("mic", InputStatus::Silent);
    let before = rig.runner.input_routes().next().unwrap().id;
    let (ctl, mixer) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) });
    let (show, settings) = (rig.runner.show().clone(), rig.runner.settings().clone());
    let mut next = Runner::new(show, PathBuf::from("media"), settings, ctl, rig.loader.clone());
    rig.rig.runner.carry_over(&mut next);
    (rig.rig.runner, rig.rig.mixer) = (next, mixer);
    let route = rig.runner.input_routes().next().unwrap();
    assert!(route.id != before && route.input == "mic");
    assert_eq!(rig.runner.input_problem("mic"), Some(InputProblem::Silent));
    rig.set_status("mic", InputStatus::Running);
    rig.run(50);
    rig.start("1");
    near(rig.run(50)[0], 0.5);
}

#[test]
fn a_preview_plays_it_on_the_preview_output() {
    let mut rig = Live::new(vec![live_with("1", "mic", |l| l.duration = Some(0.5))]);
    let id = id_of(&rig, "1");
    rig.act(Action::Preview(id));
    assert_eq!(rig.notices(), [Notice::NoPreviewOutput]);
    let mut settings = rig.runner.settings().clone();
    settings.preview_channel = Some(3);
    rig.runner.set_settings(settings);
    rig.act(Action::Preview(id));
    heard(rig.run(100), 0.0, 0.5);
    let preview = rig.runner.state(rig.now()).preview.unwrap();
    assert!(preview.playing && (preview.progress - 0.2).abs() < 0.05, "{preview:?}");
    assert!(rig.active().is_empty());
    rig.run(500);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "over");
    rig.act(Action::Preview(id));
    rig.run(50);
    rig.act(Action::Preview(id));
    heard(rig.run(50), 0.0, 0.0);
    assert_eq!(rig.notices(), []);
}

#[test]
fn a_preview_device_takes_the_input_in_while_it_plays_it() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    let id = id_of(&rig, "1");
    let mut settings = rig.runner.settings().clone();
    settings.preview_device = Some("Headphones".into());
    rig.runner.set_settings(settings);
    let (ctl, mut headphones) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    rig.runner.set_preview_engine(Some(ctl));
    rig.run(50);
    assert_eq!(rig.runner.input_routes().count(), 1);
    rig.act(Action::Preview(id));
    let mut out = [0.0; 2 * PACKET];
    for _ in 0..10 {
        heard(rig.run(10), 0.0, 0.0);
        headphones.process(&mut out);
    }
    near(out[19], 0.5);
    assert!(rig.lines.values().any(|line| line.engine == InputEngine::Preview));
    rig.act(Action::StopPreview);
    rig.run(20);
    assert_eq!(rig.runner.input_routes().count(), 1);
}

/// One that is only edited, on an input nothing else plays; what is wrong with that is told with its title.
#[test]
fn a_live_cue_that_is_only_edited_is_previewed() {
    let mut rig = Live::new(vec![live("1", "mic")]);
    let mut settings = rig.runner.settings().clone();
    settings.preview_channel = Some(3);
    rig.runner.set_settings(settings);
    let draft = |input| Cue { title: "Phone".into(), ..live_with("", input, |l| l.duration = Some(0.5)) };
    rig.runner.preview_cue(draft("mic"));
    heard(rig.run(100), 0.0, 0.5);
    rig.run(500);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "over");
    assert_eq!(rig.notices(), []);
    rig.runner.preview_cue(draft("gone"));
    let told = rig.notices();
    let [Notice::LiveSilent { cue, .. }] = &told[..] else { panic!("{told:?}") };
    assert_eq!(cue.title, "Phone");
}

/// A live cue that is over rings on without its input, which another cue may have.
#[test]
fn a_live_cue_rings_on_without_its_input() {
    let effect =
        Effect::new(EffectKind::Delay(Delay { time: 0.1, feedback: 0.8, wet: 1.0, ..Delay::default() }));
    let cue = live_with("1", "mic", |live| (live.duration, live.effects) = (Some(0.3), vec![effect].into()));
    let mut rig = Live::new(vec![cue, live("2", "line")]);
    rig.act(Action::Go);
    rig.run(350);
    assert!(rig.active().is_empty());
    assert_eq!(rig.runner.state(rig.now()).tails.len(), 1);
    let mut show = rig.runner.show().clone();
    show.inputs.remove(0);
    rig.runner.set_show(show);
    rig.run(50);
    assert!(rig.runner.input_routes().all(|route| route.input != "mic"));
    assert!(rig.run(20)[0] > 0.05, "still heard");
}

#[test]
fn a_state_with_a_live_cue_is_taken_on() {
    let cues = vec![live_with("1", "mic", |live| live.duration = Some(2.0)), live("2", "line")];
    let mut lead = Live::new(cues);
    lead.act(Action::Go);
    lead.act(Action::Go);
    lead.run(400);
    let mut beside = Live::new(Vec::new());
    beside.rig.runner.set_show(lead.runner.show().clone());
    beside.plays.insert("mic", 0.5);
    let snapshot = lead.runner.snapshot(lead.now());
    let now = beside.now();
    let compared = beside.runner.take_over_state(&snapshot, Duration::ZERO, now);
    assert!(compared.lacks.is_empty(), "{compared:?}");
    beside.run(300);
    assert_eq!(beside.active(), ["1", "2"]);
    assert!((elapsed(&beside, "1") - 0.7).abs() < 0.03, "{}", elapsed(&beside, "1"));
    let last = beside.run(10);
    assert!(last.iter().any(|sample| *sample > 0.1), "its input is heard: {last:?}");
    beside.run(1400);
    assert_eq!(beside.active(), ["2"], "the one with a duration is over");
}
