use jq_show::{
    Bus, BusSend, CurveRef, DuckKey, FadeCurve, FadeDomain, FadeShape, GoToCue, GroupCue, NetDevice,
    PlaylistCue, PlaylistItem, SoundCue, StartStopAction, Stopwatch, Targets, WaitCue,
};

use super::*;
use crate::runner::{Action, Control};

mod busses;
mod edits;
mod effects;
mod lines;
mod live;
mod properties;
mod storm;
mod suggestions;
mod timecode;

/// Cue 1 "Rain" and 10 "Storm, rain" sound, 2 waits, 3 is a group with 3.1 in it.
fn show() -> Show {
    let cue = |number: &str, title: &str, kind: CueKind| Cue {
        number: number.into(),
        title: title.into(),
        ..Cue::new(kind)
    };
    let sound = || CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()]));
    let inner = cue("3.1", "Inside", sound());
    Show {
        cues: vec![
            cue("1", "Rain", sound()),
            cue("2", "Break", CueKind::Wait(WaitCue { duration: 1.0 })),
            cue("3", "Both", CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() })),
            cue("10", "Storm, rain", sound()),
        ],
        stopwatches: vec![Stopwatch { id: "a".into(), name: "Act 1/2".into(), countdown: None }],
        soundboard: vec![jq_show::BoardPage::new("Act 1".into()), jq_show::BoardPage::new("Act 2".into())],
        ..Show::default()
    }
}

/// How long the file of every sound cue is.
const FILE_SECS: f64 = 100.0;

/// What the tests change of a [`Scene`]: the cues by their place in the list.
#[derive(Clone, Default)]
struct Now {
    running: Vec<usize>,
    selected: Vec<usize>,
    playhead: Option<usize>,
    edit: bool,
    undo: bool,
    clipboard: bool,
    curves: Vec<LibraryCurve>,
    chains: Vec<LibraryChain>,
}

impl Now {
    fn with<T>(&self, show: &Show, f: impl FnOnce(&Scene) -> T) -> T {
        let ids = |places: &[usize]| places.iter().map(|at| show.cues[*at].id).collect::<Vec<_>>();
        let (running, selected) = (ids(&self.running), ids(&self.selected));
        f(&Scene {
            show,
            playhead: self.playhead.map(|at| show.cues[at].id),
            selected: &selected,
            active: &|| running.clone(),
            runs: &|id| running.contains(&id),
            lengths: &|_, _| Some(FILE_SECS),
            edit: self.edit,
            undo: self.undo,
            redo: false,
            clipboard: self.clipboard,
            curves: &self.curves,
            chains: &self.chains,
        })
    }

    fn check(&self, show: &Show, line: &str) -> Result<Plan, Problem> {
        match parse(line).expect("a line") {
            Ok(command) => self.with(show, |scene| command.check(scene)),
            Err((problem, _)) => Err(problem),
        }
    }

    /// The words suggested after `line`.
    fn next(&self, show: &Show, line: &str) -> Vec<String> {
        let completion = self.with(show, |scene| complete(line, scene));
        completion.suggestions.into_iter().map(|suggestion| suggestion.insert).collect()
    }
}

/// Everything runs, as the show plays.
fn playing() -> Now {
    Now { running: vec![0, 1, 2, 3], ..Now::default() }
}

fn editing() -> Now {
    Now { edit: true, ..Now::default() }
}

/// The key of the form `line` is.
fn key(line: &str) -> &'static str {
    match parse(line) {
        Some(Ok(Command(What::Form { form, .. }))) => form.key,
        other => panic!("{line}: {other:?}"),
    }
}

fn wrong(line: &str) -> Problem {
    parse(line).unwrap().expect_err(line).0
}

fn volume_cue<'a>(show: &'a Show, number: &str) -> &'a jq_show::VolumeCue {
    let CueKind::Volume(volume) = &numbered(show, number).kind else { panic!("{number}") };
    volume
}

/// The sends a volume cue fades, and whether it fades the level of its targets.
fn fades(show: &Show, number: &str) -> (Vec<(String, f64)>, bool) {
    let volume = volume_cue(show, number);
    let sends = volume.faded_sends().iter().map(|send| (send.bus.clone(), send.level_db));
    (sends.collect(), volume.fades_level())
}

/// The lines of the design: the key of each command and how it is typed.
const LINES: &[(&str, &str)] = &[
    ("go", "go"),
    ("cue.go", "cue 12 go"),
    ("cue.start", "cue 1 start"),
    ("cue.start", "cue 1 start at 5"),
    ("cue.start", "playhead start at 5"),
    ("cue.load", "cue 1 load at 5"),
    ("cue.load", "playhead load at 5"),
    ("cue.stop", "cue 1 stop"),
    ("cue.fade", "cue 1 fade"),
    ("cue.fade", "cue 1 fade over 3"),
    ("cue.pause", "cue 1 pause"),
    ("cue.resume", "cue 1 resume"),
    ("cue.toggle_pause", "cue 1 toggle-pause"),
    ("cue.restart", "cue 1 restart"),
    ("cue.restart", "selected restart"),
    ("cue.exit_loop", "cue 1 exit-loop"),
    ("cue.cancel_fade", "cue 1 cancel fade"),
    ("cue.cancel_follow", "cue 1 cancel follow"),
    ("cue.jump", "cue 1 jump to 1:30"),
    ("cue.jump", "cue 1 jump by 5"),
    ("cue.jump", "cue 1 jump to mark 2"),
    ("cue.jump", "cue 1 jump by -5"),
    ("cue.jump", "cue 1 jump to end"),
    ("cue.jump", "cue 1 jump to next-item"),
    ("cue.live", "cue 1 live volume -6 over 3"),
    ("cue.live", "cue 1 live volume by 3"),
    ("cue.live", "cue 1 thru 5 live volume by -3 and pan -10 over 2"),
    ("cue.reset", "cue 1 reset"),
    ("cue.reset", "cue 1 reset over 3"),
    ("cue.preview", "cue 1 preview"),
    ("preview.stop", "preview stop"),
    ("goto.cue", "goto cue 12"),
    ("goto.cue", "goto selected"),
    ("goto.next", "goto next"),
    ("goto.previous", "goto previous"),
    ("goto.next_scene", "goto next-scene"),
    ("goto.previous_scene", "goto previous-scene"),
    ("goto.running", "goto running"),
    ("stop_all", "stop-all"),
    ("fade_all", "fade-all"),
    ("fade_all", "fade-all over 3"),
    ("pause_all", "pause-all"),
    ("resume_all", "resume-all"),
    ("toggle_pause_all", "toggle-pause-all"),
    ("panic", "panic"),
    ("oops", "oops"),
    ("stopwatch.start", "stopwatch \"Act 1\" start"),
    ("stopwatch.stop", "stopwatch \"Act 1\" stop"),
    ("stopwatch.reset", "stopwatch \"Act 1\" reset"),
    ("stopwatch.restart", "stopwatch \"Act 1\" restart"),
    ("bus.live", "bus \"Main\" live volume -6 over 2"),
    ("bus.live", "bus \"Main\" live volume by -3"),
    ("bus.mute", "bus \"Main\" mute on"),
    ("bus.mute", "bus \"Main\" mute off"),
    ("bus.mute", "bus \"Main\" mute toggle"),
    ("bus.reset", "bus \"Main\" reset"),
    ("bus.set", "bus \"Main\" set volume -3"),
    ("bus.set", "bus \"Main\" set reverb 2 decay 4 and volume -3"),
    ("bus.add", "bus \"Main\" add effects eq + telephone"),
    ("bus.remove", "bus \"Main\" remove effects reverb 2"),
    ("bus.live", "bus \"Main\" live reverb off"),
    ("cue.set", "cue 1 set eq band 2 gain -3 and reverb wet 40"),
    ("cue.set", "cue 1 set effects none"),
    ("cue.add", "cue 1 add effects \"Cave\""),
    ("cue.live", "cue 1 live reverb wet by 10 over 3"),
    ("cue.set", "cue 4 set targets bus-effects \"Main\""),
    ("insert", "insert effects"),
    ("cue.set", "cue 1 set bus \"Main\""),
    ("cue.add", "cue 1 add bus \"Foyer\" at -6"),
    ("cue.remove", "cue 1 remove bus \"Foyer\""),
    ("board.fade", "board fade"),
    ("board.stop", "board stop"),
    ("page.open", "page 2 open"),
    ("page.open", "page next open"),
    ("page.open", "page previous open"),
    ("cue.set", "cue 1 set volume -6 and pan left"),
    ("cue.set", "cue 1 set volume -6"),
    ("cue.set", "set volume by -3"),
    ("cue.armed", "cue 1 armed"),
    ("cue.armed", "cue 1 thru 3 armed toggle"),
    ("cue.armed", "armed off"),
    ("cue.flag", "cue 1 flag"),
    ("cue.flag", "cue 1 flag on"),
    ("cue.flag", "cue 1 flag \"check level\""),
    ("cue.set", "cue 1 set pan -50"),
    ("cue.set", "cue 4 set targets cue 5 + 6"),
    ("cue.set", "cue 9 set jump to mark next"),
    ("cue.set", "cue 1 set curve slow-top"),
    ("cue.set", "cue 1 set second-trigger exit-loop"),
    ("cue.set", "cue 7 set messages '/light/go 1' + '/haze 0.5'"),
    ("cue.flag", "cue 1 flag off"),
    ("cue.flag", "cue 1 flag toggle"),
    ("cue.set", "cue 1 set title \"Heavy rain\""),
    ("cue.set", "cue 1 set notes none"),
    ("cue.add", "cue 1 add marks 12.5"),
    ("cue.remove", "cue 1 remove vamps 10 thru 20"),
    ("cue.add", "cue 4 add targets cue 6"),
    ("cue.set", "cue 4 set targets previous"),
    ("cue.set", "cue 4 set targets bus \"Main\""),
    ("cue.set", "cue 4 set targets bus-fader \"Main\""),
    ("cue.set", "cue 9 set jump to 1:30"),
    ("cue.set", "cue 9 set jump by -5"),
    ("cue.set", "cue 1 set follow start by 2.5"),
    ("cue.set", "cue 1 set follow end by 1"),
    ("cue.set", "cue 1 set normalized off"),
    ("cue.delete", "cue 1 delete"),
    ("cue.duplicate", "cue 1 duplicate after cue 5"),
    ("cue.duplicate", "cue 1 duplicate linked"),
    ("cue.duplicate", "cue 1 duplicate before linked"),
    ("cue.move", "cue 1 move after cue 5"),
    ("cue.move", "cue 1 move before cue 5"),
    ("cue.move", "cue 1 move after"),
    ("cue.link", "cue 1 link to cue 5"),
    ("cue.unlink", "cue 1 unlink"),
    ("cue.group", "cue 1 thru 3 group"),
    ("cue.ungroup", "cue 4 ungroup"),
    ("cue.copy", "cue 1 copy"),
    ("cue.cut", "cue 1 cut"),
    ("paste", "paste after cue 1"),
    ("paste", "paste linked after cue 1"),
    ("paste", "paste"),
    ("paste", "paste linked"),
    ("cue.replace", "cue 1 replace"),
    ("cue.swap", "cue 1 swap"),
    ("cue.restore_preset", "cue 1 restore preset"),
    ("cue.detach_preset", "cue 1 detach preset"),
    ("cue.choose_file", "cue 1 choose file"),
    ("cue.waveform", "cue 1 open waveform"),
    ("cue.select", "cue 1 thru 5 select"),
    ("cue.select", "cue * select"),
    ("cue.deselect", "cue * deselect"),
    ("cue.deselect", "deselect"),
    ("cue.select_targets", "cue 4 select targets"),
    ("cue.select_targets", "select targets"),
    ("insert", "insert wait after cue 5"),
    ("insert", "insert placeholder after"),
    ("item.set", "cue 8 item 3 set volume -3"),
    ("item.set", "item 3 set pan none"),
    ("item.delete", "cue 8 item 2 thru 4 + 6 - 3 delete"),
    ("item.move", "cue 8 item 3 move before item 1"),
    ("item.choose_file", "cue 8 item 3 choose file"),
    ("item.insert", "cue 8 insert item after item 3"),
    ("item.insert", "insert item"),
    ("undo", "undo"),
    ("undo", "undo 3"),
    ("redo", "redo"),
    ("redo", "redo 3"),
    ("show.save", "show save"),
    ("show.save_as", "show save-as"),
    ("show.new", "show new"),
    ("show.open", "show open"),
    ("show.close", "show close"),
    ("show.renumber", "show renumber"),
    ("show.reset", "show reset"),
    ("take_over", "take-over"),
    ("show.revert", "show revert"),
    ("show.set", "show set mode show"),
    ("show.set", "show set mode edit"),
    ("show.set", "show set mode toggle"),
    ("show.set", "show set locked on"),
    ("show.set", "show set locked off and mode edit"),
    ("panel.open", "panel inspector open"),
    ("panel.close", "panel transport close"),
    ("panel.toggle", "panel cues toggle"),
    ("panel.toggle", "panel running toggle"),
    ("panel.toggle", "panel playhead toggle"),
    ("panel.toggle", "panel stopwatches toggle"),
    ("panel.toggle", "panel soundboard toggle"),
    ("panel.toggle", "panel commands toggle"),
    ("groups.open", "groups open"),
    ("groups.close", "groups close"),
    ("fullscreen", "fullscreen toggle"),
    ("settings.open", "settings open"),
    ("settings.inputs", "settings inputs open"),
    ("settings.output_routing", "settings output-routing open"),
    ("settings.input_routing", "settings input-routing open"),
    ("settings.busses", "settings busses open"),
    ("settings.devices", "settings devices open"),
    ("settings.stopwatches", "settings stopwatches open"),
    ("find", "find"),
    ("clear", "clear"),
    ("help", "help"),
    ("help", "help volume"),
];

/// A show with a cue of every type, numbered by its name, a button's own cue `b` and what settings can name.
fn all_types() -> Show {
    let mut show = Show::default();
    let previous = || Targets::Previous(jq_show::PreviousKeyword::Previous);
    let control = |kind| CueKind::control(kind, previous());
    let inner = Cue { number: "inner".into(), ..Cue::new(CueKind::Sound(SoundCue::new("c.wav"))) };
    let kinds = [
        ("scene", CueKind::Scene(jq_show::SceneCue {})),
        ("sound", CueKind::Sound(SoundCue::new("a.wav"))),
        ("list", CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()]))),
        ("group", CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() })),
        ("wait", CueKind::Wait(WaitCue { duration: 1.0 })),
        ("fade", control(ControlKind::Volume)),
        ("start", control(ControlKind::StartStop)),
        ("pause", control(ControlKind::Pause)),
        ("pan", control(ControlKind::Pan)),
        ("rate", control(ControlKind::Rate)),
        ("jump", control(ControlKind::Position)),
        ("exit", control(ControlKind::ExitLoop)),
        ("reset", control(ControlKind::Reset)),
        ("fx", control(ControlKind::Effect)),
        ("watch", control(ControlKind::Stopwatch)),
        ("osc", CueKind::Osc(jq_show::OscCue::default())),
        ("midi", CueKind::Midi(jq_show::MidiCue::default())),
        ("goto", CueKind::GoTo(GoToCue::default())),
        ("live", CueKind::Live(jq_show::LiveCue::new("i1"))),
        ("tc", CueKind::Timecode(jq_show::TimecodeCue::default())),
    ];
    show.cues =
        kinds.into_iter().map(|(number, kind)| Cue { number: number.into(), ..Cue::new(kind) }).collect();
    let cell = jq_show::Cell { column: 0, row: 0 };
    let own = Cue { number: "b".into(), ..Cue::new(CueKind::Sound(SoundCue::new("b.wav"))) };
    let mut page = jq_show::BoardPage::new("Page".into());
    let content = jq_show::ButtonContent::Cue(Box::new(own));
    page.buttons.push(jq_show::BoardButton { id: jq_show::ButtonId::new(), cell, content });
    show.soundboard.push(page);
    show.busses.push(Bus::new("o2", "Foyer"));
    let (id, name) = ("d1".to_owned(), "Light desk".to_owned());
    show.devices.push(NetDevice { id, name, host: "10.0.0.1".into(), port: 8000, template: None });
    show.stopwatches.push(Stopwatch { id: "a".into(), name: "Act 1".into(), countdown: None });
    show.inputs = vec![jq_show::Input::new("i1", "Mic 1"), jq_show::Input::new("i2", "Player")];
    show
}

/// Edit mode with the first cue selected: the scene of [`all_types`], which no number stands for.
fn with_scene() -> Now {
    Now { selected: vec![0], ..editing() }
}

/// Does `line` to `show` as the show thread does.
fn done(show: &mut Show, line: &str) -> Result<Plan, Problem> {
    let plan = with_scene().check(show, line)?;
    assert!(plan.edits && plan.incoming.is_empty(), "{line}");
    let cues = match &plan.edit {
        Some(Edit::Set(settings)) => changed(settings, &plan.cues, show, &|_, _| Some(FILE_SECS)),
        Some(Edit::Items(cue)) => vec![(**cue).clone()],
        Some(Edit::Bus { bus, level_db, effects }) => {
            let bus = show.busses.iter_mut().find(|own| own.id == *bus).unwrap();
            bus.level_db = level_db.unwrap_or(bus.level_db);
            bus.effects = effects.clone().unwrap_or(std::mem::take(&mut bus.effects));
            Vec::new()
        }
        other => panic!("{line}: {other:?}"),
    };
    for cue in cues {
        let id = cue.id;
        *show.cue_mut(id).unwrap() = cue;
    }
    Ok(plan)
}

fn numbered<'a>(show: &'a Show, number: &str) -> &'a Cue {
    show.all().into_iter().find(|cue| cue.number == number).unwrap()
}

/// "Slow burn" in two libraries, "Snap" in one.
fn library_curves() -> Vec<LibraryCurve> {
    let curve = |library: &str, name: &str, domain, shape| LibraryCurve {
        library: library.into(),
        curve: FadeCurve {
            preset: Some(CurveRef {
                library: uuid::Uuid::from_u128(library.len() as u128),
                preset: name.to_lowercase(),
                name: name.into(),
            }),
            ..FadeCurve::new(domain, shape)
        },
    };
    let drawn = FadeShape::Custom(FadeShape::SCurve.points(true));
    vec![
        curve("House", "Slow burn", FadeDomain::Fader, drawn),
        curve("Mine", "Slow burn", FadeDomain::Decibel, FadeShape::EaseIn),
        curve("Mine", "Snap", FadeDomain::Fader, FadeShape::EaseOut),
    ]
}
