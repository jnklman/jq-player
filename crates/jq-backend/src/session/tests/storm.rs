//! Random lines of the command line and random OSC and MIDI messages, one after the other: each does what it announced
//! or leaves the show as it was, and a line is one undo step.

use jq_core::command::{Edit, Expect, Scene, complete, parse};

use super::*;

const NUMBERS: &[&str] = &[
    "0",
    "1",
    "2",
    "3",
    "5",
    "7",
    "12",
    "-3",
    "-12",
    "0.5",
    "1.5",
    "50",
    "100",
    "-50",
    "-inf",
    "1:30",
    "99999",
    "-99999",
    "0.0001",
    "340282340000000000000000000000000000000",
];
const TEXTS: &[&str] =
    &["\"Main\"", "\"\"", "\"x\"", "\"/a 1\"", "\"note 1 60\"", "\"note 1 60 127\"", "\"msc go 12\""];

struct Dice(fastrand::Rng);

impl Dice {
    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.0.usize(..of.len())].clone()
    }

    fn one_in(&mut self, sides: usize) -> bool {
        self.0.usize(..sides) == 0
    }
}

/// A line that can be read, made of what is suggested; `None` if none came of it.
fn line(dice: &mut Dice, scene: &Scene) -> Option<String> {
    let mut line = String::new();
    for _ in 0..25 {
        let next = complete(&line, scene);
        let fits: Vec<_> = next.suggestions.iter().filter(|word| word.off.is_none()).collect();
        let types = match next.expects {
            None => fits.is_empty(),
            Some(Expect::Value(_) | Expect::Time | Expect::Step(_) | Expect::AnyValue) => {
                fits.is_empty() || dice.one_in(2)
            }
            Some(_) => fits.is_empty() || dice.one_in(4),
        };
        if types {
            line += if dice.one_in(3) { dice.pick(TEXTS) } else { dice.pick(NUMBERS) };
        } else {
            line.truncate(next.start);
            line += &fits[dice.0.usize(..fits.len())].insert;
        }
        if matches!(parse(&line), Some(Ok(_))) && dice.one_in(3) {
            return Some(line);
        }
        line.push(' ');
    }
    None
}

fn osc_message(dice: &mut Dice) -> osc::Message {
    let of_cue: &[&str] = &[
        "go",
        "start",
        "stop",
        "fade",
        "fade/1",
        "pause",
        "resume",
        "pausetoggle",
        "restart",
        "exitloop",
        "keep",
        "cancelfollow",
        "nextitem",
        "jumpend",
        "preview",
        "armed",
        "armed/toggle",
        "flag",
        "flag/toggle",
        "volume",
        "pan",
        "rate",
        "transpose",
        "reset",
        "position",
        "mark",
        "volume/+",
        "rate/-",
        "position/+",
        "pan/relative",
        "eq",
        "reverb/toggle",
        "reverb/wet",
        "reverb/2/decay",
        "eq/band/2/freq",
        "eq/band/99/q",
        "delay/time/+",
        "gate/range",
        "stereo/width",
        "lofi/bit-depth",
        "loadat",
        "startat",
        "playhead",
        "level",
        "volume/live",
        "volume/+/1e30",
        "position/-/3",
        "eq/band/0/gain",
        "compressor/ratio",
    ];
    let of_show: &[&str] = &[
        "/go",
        "/stop",
        "/panic",
        "/fade",
        "/fade/2",
        "/pause",
        "/resume",
        "/oops",
        "/reset",
        "/reset/edits",
        "/go/1",
        "/playhead/next",
        "/playhead/previous",
        "/playhead/3",
        "/playhead/nextscene",
        "/playhead/running",
        "/loadAt",
        "/startAt",
        "/preview/stop",
        "/stopwatch/x/start",
        "/bus/main/volume",
        "/bus/main/volume/+",
        "/bus/main/mute",
        "/bus/main/reset",
        "/bus/main/reverb/wet",
        "/bus/main/eq/toggle",
        "/board/press/1/1",
        "/board/fade",
        "/board/page/next",
        "",
        "/",
        "//",
        "/cue",
        "/cue/",
        "/cue/1",
        "/workspace/x/go",
        "/cue//go",
        "/cue/[/stop",
        "/cue/[1-/stop",
        "/cue/\u{0}/go",
        "/cue/ä*/stop",
    ];
    let address = if dice.one_in(3) {
        dice.pick(of_show).to_owned()
    } else {
        let cue =
            dice.pick(&["1", "2", "3", "4", "5", "*", "?", "[1-3]", "running", "playhead", "selected", "x"]);
        format!("/cue/{cue}/{}", dice.pick(of_cue))
    };
    let args = [
        "0", "1", "-1", "0.5", "3", "-90", "100", "1e30", "-1e30", "1e-30", "1e400", "-inf", "nan", "x",
        "\"1\"", "\"\"",
    ];
    let args: Vec<&str> = (0..dice.0.usize(..4)).map(|_| dice.pick(&args)).collect();
    osc::decode_text(format!("{address} {}", args.join(" ")).as_bytes()).pop().unwrap_or_default()
}

/// Puts a show of cues of every kind into `dir`, with a sound of a second.
fn show_in(dir: &Path) {
    let previous = || Targets::Previous(PreviousKeyword::Previous);
    let control = |kind| CueKind::control(kind, previous());
    let effect = |kind| jq_show::Effect::new(jq_show::EffectKind::new(kind, false));
    let sound = || CueKind::Sound(SoundCue::new("a.wav"));
    let mut kinds = vec![
        sound(),
        CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into(), "a.wav".into(), "gone.wav".into()])),
        CueKind::Group(GroupCue { cues: vec![Cue::new(sound()), Cue::new(sound())], ..GroupCue::default() }),
        CueKind::Wait(WaitCue { duration: 1.0 }),
        CueKind::Scene(SceneCue {}),
        sound(),
        CueKind::Osc(OscCue::default()),
        CueKind::GoTo(GoToCue::default()),
        CueKind::Live(LiveCue::new("i1")),
    ];
    use ControlKind as C;
    let controls = [
        C::StartStop,
        C::Pause,
        C::Volume,
        C::Pan,
        C::Rate,
        C::Position,
        C::ExitLoop,
        C::Reset,
        C::Stopwatch,
        C::Effect,
    ];
    kinds.extend(controls.map(control));
    let mut cues: Vec<Cue> = kinds.into_iter().map(Cue::new).collect();
    for (at, cue) in cues.iter_mut().enumerate().filter(|(at, _)| *at != 4) {
        cue.number = (at + 1).to_string();
    }
    let mut busses = vec![Bus::new("main", "Main"), Bus::new("b", "Foyer")];
    busses[0].effects = vec![effect(jq_show::EffectType::Reverb), effect(jq_show::EffectType::Eq)].into();
    let inputs = vec![Input::new("i1", "Mic 1")];
    let stopwatches = vec![Stopwatch { id: "x".into(), name: "x".into(), countdown: None }];
    let show = Show { name: "Show".into(), cues, busses, inputs, stopwatches, ..Show::default() };
    let file = ShowFile::create(dir, show, false, true).unwrap();
    let mut wav =
        b"RIFF\x24\x3e\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x80\x3e\0\0"
            .to_vec();
    wav.extend((0..8000u32).flat_map(|frame| ((frame % 50) as i16 * 200).to_le_bytes()));
    std::fs::write(file.media_dir().join("a.wav"), wav).unwrap();
}

fn storm(seed: u64, steps: usize) {
    let mut dice = Dice(fastrand::Rng::with_seed(seed));
    let dir = tempdir("storm");
    let (writer, _) = Writer::spawn();
    show_in(&dir);
    let mut session = open_session(&dir, &writer);
    let notices = &mut Vec::new();
    let mut now = Instant::now();
    for step in 0..steps {
        if session.settings.show_mode && dice.one_in(10) {
            let _ = session.edit(EditOp::LockShowMode { locked: false }, notices);
            session.set_show_mode(false, notices).unwrap();
        }
        let all: Vec<CueId> = session.editor.show().cues.iter().map(|cue| cue.id).collect();
        let selected: Vec<CueId> = all.iter().filter(|_| dice.one_in(6)).copied().collect();
        if dice.one_in(3) {
            let message = osc_message(&mut dice);
            let before = session.editor.revision();
            let changed = session.osc_message(message.clone(), Some(&selected), notices, &mut Vec::new());
            assert_eq!(changed, session.editor.revision() != before, "{seed}/{step} {message:?}");
        } else {
            let runner = &session.runner;
            let scene = Scene {
                show: runner.show(),
                playhead: runner.playhead_cue(),
                selected: &selected,
                active: &|| runner.running_roots(),
                runs: &|cue| runner.runs(cue),
                lengths: &|_, _| None,
                edit: !session.settings.show_mode,
                undo: session.editor.can_undo(),
                redo: session.editor.can_redo(),
                clipboard: !session.clipboard.is_empty(),
                curves: &session.libraries.curves(),
                chains: &session.libraries.chains(),
            };
            let Some(line) = line(&mut dice, &scene) else { continue };
            let command = parse(&line).unwrap().unwrap();
            let before = session.editor.show().clone();
            let (changed, done) = session.command(&command, &selected, notices);
            let after = session.editor.show().clone();
            match done {
                Ok(Ok(done)) if done.plan.edits && !matches!(done.plan.edit, Some(Edit::Ui(_))) => {
                    assert!(changed || after == before, "{seed}/{step} {line}: changed in silence");
                    if after != before && !session.settings.show_mode {
                        edit(&mut session, EditOp::Undo).unwrap();
                        let back = session.editor.show();
                        assert!(*back == before, "{seed}/{step} {line}: more than one step");
                        edit(&mut session, EditOp::Redo).unwrap();
                    }
                }
                Ok(_) => {}
                // Several steps can end where one brings the lock of show mode back.
                Err(_) if line.starts_with("undo") || line.starts_with("redo") => {}
                Err(error) => assert!(after == before, "{seed}/{step} {line}: half done, {error:?}"),
            }
        }
        assert_eq!(session.editor.show().cues, session.runner.show().cues, "{seed}/{step}");
        session.media_tick(notices);
        now += Duration::from_millis(dice.0.u64(..400));
        session.runner.tick(now);
        session.runner.state(now);
        notices.clear();
    }
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

/// `STORM_SEEDS=from..to` tries others and more of them.
#[test]
fn anything_said_by_line_or_osc_is_done_or_refused() {
    let seeds = std::env::var("STORM_SEEDS").ok();
    let seeds = seeds.as_deref().and_then(|seeds| seeds.split_once("..")).unwrap_or(("0", "3"));
    for seed in seeds.0.parse().unwrap()..seeds.1.parse().unwrap() {
        storm(seed, 100);
    }
}
