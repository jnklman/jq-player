//! The commands there are: one table, which parsing, suggestions and help all read.

use jq_show::{ControlKind, Cue, CueKind, StopwatchAction};

use super::parse::Typed;
use super::pick::Pick;
use super::setting::{Field, Verb};
use super::{NewCue, Switch, Ui, plays_file};
use crate::keys::ControlAction;

/// A part of a command, one word or several.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Part {
    /// A fixed word.
    Word(&'static str),
    /// A fixed word others follow that say what is done, and the key of what it is about.
    Lead(&'static str, &'static str),
    /// Who it is done to: `cue 1 thru 5 + 8 - 3`, `selected`, `running`, `playhead`. Where the form is [`Form::bare`] it
    /// may be left out.
    Cues,
    /// `item 3 thru 5`, of a playlist.
    Items,
    /// A stopwatch's name.
    Watch,
    /// A bus's name.
    Bus,
    /// What becomes of a bus's mute: `on`, `off` or `toggle`; left out: on.
    Mute,
    /// A soundboard page's number or name, `next` or `previous`.
    Page,
    /// One of [`PANELS`].
    Panel,
    /// One of [`TYPES`].
    Type,
    /// Properties and what they are to be, `and` between them.
    Settings(Verb),
    /// What becomes of a property with a command of its own: `on`, `off` or `toggle`, for the flag also its note; left
    /// out: on.
    Switch(Field),
    /// The same as [`Part::Settings`] for the show's mode and lock.
    Modes,
    /// `to …` or `by …`.
    Jump,
    /// `to` and one cue.
    To,
    /// One cue.
    Goal,
    /// How many times, from 1; may be left out.
    Count,
    /// A word to be explained; may be left out.
    Topic,
    /// Options that may be left out, in any order.
    May(&'static [Opt]),
    /// One that has to be there.
    Must(Opt),
}

/// What says how something is done; each has a word of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opt {
    /// `over` and how long it takes.
    Over,
    /// `at` and a time in the cue.
    At,
    Linked,
    /// `after` or `before`, and cues; without them the selected ones.
    Place,
    /// `after item 3`.
    ItemPlace,
}

/// What a command does that OSC has no address for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Set,
    Live,
    Jump,
    Preview,
    Stopwatch(StopwatchAction),
    /// The live fader of a bus.
    BusLive,
    BusMute,
    BusReset,
    /// The saved level and effects of a bus.
    BusSet,
    OpenPage,
    Delete,
    Duplicate,
    Move,
    Link,
    Unlink,
    Group,
    Ungroup,
    Copy,
    Cut,
    Paste,
    /// With what is on the clipboard; `true`: they are on it afterwards.
    Replace(bool),
    PresetReset,
    PresetDetach,
    SetItems,
    DeleteItems,
    MoveItems,
    /// Picks another file for the item.
    ItemFile,
    /// Picks files to add to the playlist.
    AddItems,
    Insert,
    Renumber,
    Undo,
    Redo,
    Modes,
    Panel(Switch),
    Ui(Ui),
    Help,
}

impl Act {
    /// Whether it can be done to `cue`.
    pub fn fits(self, cue: &Cue) -> bool {
        let kind = &cue.kind;
        match self {
            Self::Link => cue.can_link(),
            Self::Unlink => cue.link.is_some(),
            Self::Ungroup => matches!(kind, CueKind::Group(_)),
            Self::PresetReset | Self::PresetDetach => cue.preset.is_some(),
            Self::Ui(Ui::File | Ui::Waveform) => matches!(kind, CueKind::Sound(_)),
            Self::Ui(Ui::SelectTargets) => kind.has_targets(),
            Self::SetItems | Self::DeleteItems | Self::MoveItems | Self::ItemFile | Self::AddItems => {
                matches!(kind, CueKind::Playlist(_))
            }
            _ => true,
        }
    }
}

/// What a command is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    /// What plays; the show stays as it is.
    Plays,
    /// The show.
    Edits,
    /// The selection, the clipboard, the program.
    Program,
}

/// A command: its parts and the OSC address it stands for, or what else it does.
#[derive(Debug)]
pub(super) struct Form {
    /// Names it to the UI, which words what it does.
    pub key: &'static str,
    pub parts: &'static [Part],
    /// The address, `{cue}` for each cue; empty: there is none.
    pub osc: &'static str,
    /// The address with a time given, which is `{secs}` in it or else its argument.
    pub timed: &'static str,
    pub act: Option<Act>,
    pub effect: Effect,
    /// Refused in show mode.
    pub edits: bool,
    /// Only does something to a cue that runs.
    pub running: bool,
    /// Can only be done with one cue.
    pub one: bool,
    /// Only with one cue if a time is given.
    pub one_timed: bool,
    /// Only for cues of the main list.
    pub listed: bool,
    /// [`Form::listed`], but the selected cues wherever they are, unless a time is given: as the keys do.
    selected_anywhere: bool,
    /// Only for cues that sound.
    pub sounding: bool,
    /// Only for cues that play files, or have such in them.
    pub of_files: bool,
    /// Always names its cues, though it does not play them: alone it would be of no use.
    named: bool,
}

impl Form {
    const fn new(key: &'static str, parts: &'static [Part], effect: Effect) -> Self {
        Self {
            key,
            parts,
            osc: "",
            timed: "",
            act: None,
            effect,
            edits: false,
            running: false,
            one: false,
            one_timed: false,
            listed: false,
            selected_anywhere: false,
            sounding: false,
            of_files: false,
            named: false,
        }
    }

    const fn osc(key: &'static str, parts: &'static [Part], osc: &'static str) -> Self {
        Self { osc, ..Self::new(key, parts, Effect::Plays) }
    }

    const fn plays(key: &'static str, parts: &'static [Part], act: Act) -> Self {
        Self { act: Some(act), ..Self::new(key, parts, Effect::Plays) }
    }

    const fn edits(key: &'static str, parts: &'static [Part], act: Act) -> Self {
        Self { act: Some(act), edits: true, ..Self::new(key, parts, Effect::Edits) }
    }

    const fn program(key: &'static str, parts: &'static [Part], act: Act) -> Self {
        Self { act: Some(act), ..Self::new(key, parts, Effect::Program) }
    }

    const fn timed(self, timed: &'static str) -> Self {
        Self { timed, ..self }
    }

    /// Changes no cue, but is refused in show mode all the same, as the key that does it is.
    const fn not_in_show_mode(self) -> Self {
        Self { edits: true, ..self }
    }

    const fn running(self) -> Self {
        Self { running: true, ..self }
    }

    const fn one(self) -> Self {
        Self { one: true, ..self }
    }

    const fn one_timed(self) -> Self {
        Self { one_timed: true, ..self }
    }

    const fn listed(self) -> Self {
        Self { listed: true, ..self }
    }

    const fn listed_or_selected(self) -> Self {
        Self { listed: true, selected_anywhere: true, ..self }
    }

    const fn sounding(self) -> Self {
        Self { sounding: true, ..self }
    }

    const fn of_files(self) -> Self {
        Self { sounding: true, of_files: true, ..self }
    }

    const fn named(self) -> Self {
        Self { named: true, ..self }
    }

    /// Whether the cues `typed` means are only those of the main list.
    pub(super) fn only_listed(&self, typed: &Typed) -> bool {
        let selected = typed.cues.as_ref().is_some_and(Pick::is_selected);
        self.listed && !(self.selected_anywhere && selected && typed.at.is_none())
    }

    /// Whether it begins with the cues it is done to.
    pub fn of_cues(&self) -> bool {
        self.parts.first() == Some(&Cues)
    }

    /// Whether the cues can be left out, and the selected ones are meant then: what edits cues, changes how they play
    /// now (`live`), copies them or opens a dialog about them. What plays cues always names them.
    pub fn bare(&self) -> bool {
        let falls_back = self.effect != Effect::Plays || self.act == Some(Act::Live);
        self.of_cues() && falls_back && !self.named
    }

    /// The word that says what is done, where one does.
    pub fn verb(&self) -> Option<&'static str> {
        self.words().next()
    }

    pub fn words(&self) -> impl Iterator<Item = &'static str> {
        self.parts.iter().filter_map(|part| match part {
            Word(word) | Lead(word, _) => Some(*word),
            _ => None,
        })
    }

    /// Which of [`TOPICS`] it is listed under.
    pub fn topic(&self) -> &'static str {
        match self.key {
            "cue.live" | "cue.reset" | "bus.live" | "bus.mute" | "bus.reset" => "levels",
            "cue.set" | "cue.add" | "cue.remove" | "item.set" | "bus.set" | "bus.add" | "bus.remove" => {
                "properties"
            }
            "undo" | "redo" | "cue.copy" => "editing",
            _ => match self.effect {
                Effect::Plays => "playback",
                Effect::Edits => "editing",
                Effect::Program => "program",
            },
        }
    }

    /// Whether it makes sense for `cue`; the properties are looked at one by one.
    pub fn fits(&self, cue: &Cue) -> bool {
        let sounds = cue.is_sounding();
        let plays = !self.of_files || plays_file(cue);
        (!self.sounding || sounds) && plays && self.act.is_none_or(|act| act.fits(cue))
    }
}

use Opt::{At, ItemPlace, Linked, Over, Place};
use Part::{
    Bus, Count, Cues, Goal, Items, Jump, Lead, May, Modes, Must, Mute, Page, Panel, Settings, To, Topic,
    Type, Watch, Word,
};

const STOPWATCH: Part = Lead("stopwatch", "in.stopwatch");
const BUS: Part = Lead("bus", "in.bus");
const BOARD: Part = Lead("board", "in.board");
const PAGE: Part = Lead("page", "in.page");
const PREVIEW: Part = Lead("preview", "in.preview");
const SHOW: Part = Lead("show", "in.show");
const PANEL: Part = Lead("panel", "in.panel");
const GROUPS: Part = Lead("groups", "in.groups");
const SETTINGS: Part = Lead("settings", "in.settings");
const GOTO: Part = Lead("goto", "in.goto");
const CANCEL: Part = Lead("cancel", "in.cancel");

/// In the order they are suggested. Of two that the same words fit the first counts.
pub(super) const FORMS: &[Form] = &[
    Form::osc("go", &[Word("go")], "go"),
    // Of cues: what plays them.
    Form::osc("cue.go", &[Cues, Word("go")], "cue/{cue}/go").one().listed(),
    Form::osc("cue.start", &[Cues, Word("start"), May(&[At])], "cue/{cue}/start")
        .timed("cue/{cue}/startat")
        .one_timed()
        .listed_or_selected(),
    Form::osc("cue.stop", &[Cues, Word("stop")], "cue/{cue}/stop").running(),
    Form::osc("cue.fade", &[Cues, Word("fade"), May(&[Over])], "cue/{cue}/fade")
        .timed("cue/{cue}/fade/{secs}")
        .running(),
    Form::osc("cue.pause", &[Cues, Word("pause")], "cue/{cue}/pause").running(),
    Form::osc("cue.resume", &[Cues, Word("resume")], "cue/{cue}/resume").running(),
    Form::osc("cue.toggle_pause", &[Cues, Word("toggle-pause")], "cue/{cue}/pausetoggle").running(),
    Form::osc("cue.restart", &[Cues, Word("restart")], "cue/{cue}/restart").listed_or_selected(),
    Form::osc("cue.load", &[Cues, Word("load"), Must(At)], "").timed("cue/{cue}/loadat").one().listed(),
    Form::plays("cue.jump", &[Cues, Word("jump"), Jump], Act::Jump).running().of_files(),
    Form::osc("cue.exit_loop", &[Cues, Word("exit-loop")], "cue/{cue}/exitloop").running().of_files(),
    Form::osc("cue.cancel_fade", &[Cues, CANCEL, Word("fade")], "cue/{cue}/keep").running(),
    Form::osc("cue.cancel_follow", &[Cues, CANCEL, Word("follow")], "cue/{cue}/cancelfollow"),
    Form::osc("cue.reset", &[Cues, Word("reset"), May(&[Over])], "cue/{cue}/reset")
        .timed("cue/{cue}/reset")
        .running()
        .sounding(),
    Form::plays("cue.preview", &[Cues, Word("preview")], Act::Preview).one().sounding(),
    // What they are.
    Form::edits("cue.set", &[Cues, Word("set"), Settings(Verb::Set)], Act::Set),
    Form::plays("cue.live", &[Cues, Word("live"), Settings(Verb::Live), May(&[Over])], Act::Live)
        .running()
        .sounding(),
    Form::edits("cue.add", &[Cues, Word("add"), Settings(Verb::Add)], Act::Set),
    Form::edits("cue.remove", &[Cues, Word("remove"), Settings(Verb::Remove)], Act::Set),
    // Flags are for notes during the show, too.
    Form {
        edits: false,
        ..Form::edits("cue.flag", &[Cues, Word("flag"), Part::Switch(Field::Flag)], Act::Set)
    },
    Form::edits("cue.armed", &[Cues, Word("armed"), Part::Switch(Field::Armed)], Act::Set),
    // Where they are.
    Form::edits("cue.delete", &[Cues, Word("delete")], Act::Delete),
    Form::edits("cue.duplicate", &[Cues, Word("duplicate"), May(&[Linked, Place])], Act::Duplicate),
    Form::edits("cue.move", &[Cues, Word("move"), Must(Place)], Act::Move),
    Form::program("cue.copy", &[Cues, Word("copy")], Act::Copy).not_in_show_mode(),
    Form::edits("cue.cut", &[Cues, Word("cut")], Act::Cut),
    Form::edits("cue.replace", &[Cues, Word("replace")], Act::Replace(false)),
    Form::edits("cue.swap", &[Cues, Word("swap")], Act::Replace(true)),
    Form::edits("cue.group", &[Cues, Word("group")], Act::Group),
    Form::edits("cue.ungroup", &[Cues, Word("ungroup")], Act::Ungroup),
    Form::edits("cue.link", &[Cues, Word("link"), To], Act::Link),
    Form::edits("cue.unlink", &[Cues, Word("unlink")], Act::Unlink),
    Form::edits(
        "cue.restore_preset",
        &[Cues, Lead("restore", "in.restore"), Word("preset")],
        Act::PresetReset,
    ),
    Form::edits("cue.detach_preset", &[Cues, Lead("detach", "in.detach"), Word("preset")], Act::PresetDetach),
    Form::edits("cue.choose_file", &[Cues, Lead("choose", "in.choose"), Word("file")], Act::Ui(Ui::File))
        .one(),
    Form::program("cue.waveform", &[Cues, Lead("open", "in.open"), Word("waveform")], Act::Ui(Ui::Waveform))
        .one(),
    Form::program("cue.select", &[Cues, Word("select")], Act::Ui(Ui::Select)).named(),
    Form::program(
        "cue.select_targets",
        &[Cues, Lead("select", "in.select"), Word("targets")],
        SELECT_TARGETS,
    ),
    Form::program("cue.deselect", &[Cues, Word("deselect")], Act::Ui(Ui::Deselect)),
    // Of a playlist's items.
    Form::edits("item.set", &[Cues, Items, Word("set"), Settings(Verb::Items)], Act::SetItems).one(),
    Form::edits("item.delete", &[Cues, Items, Word("delete")], Act::DeleteItems).one(),
    Form::edits("item.move", &[Cues, Items, Word("move"), Must(ItemPlace)], Act::MoveItems).one(),
    Form::edits("item.choose_file", &[Cues, Items, Lead("choose", "in.choose"), Word("file")], Act::ItemFile)
        .one(),
    Form::edits(
        "item.insert",
        &[Cues, Lead("insert", "in.insert"), Word("item"), May(&[ItemPlace])],
        Act::AddItems,
    )
    .one(),
    // Of the whole show.
    Form::osc("stop_all", &[Word("stop-all")], "stop"),
    Form::osc("fade_all", &[Word("fade-all"), May(&[Over])], "fade").timed("fade/{secs}"),
    Form::osc("pause_all", &[Word("pause-all")], "pause"),
    Form::osc("resume_all", &[Word("resume-all")], "resume"),
    Form::osc("toggle_pause_all", &[Word("toggle-pause-all")], "pausetoggle"),
    Form::osc("panic", &[Word("panic")], "panic"),
    Form::osc("oops", &[Word("oops")], "oops"),
    Form::osc("take_over", &[Word("take-over")], "takeover"),
    Form::osc("goto.next", &[GOTO, Word("next")], "playhead/next"),
    Form::osc("goto.previous", &[GOTO, Word("previous")], "playhead/previous"),
    Form::osc("goto.next_scene", &[GOTO, Word("next-scene")], "playhead/nextscene"),
    Form::osc("goto.previous_scene", &[GOTO, Word("previous-scene")], "playhead/previousscene"),
    Form::osc("goto.running", &[GOTO, Word("running")], "playhead/running"),
    Form::osc("goto.cue", &[GOTO, Goal], "cue/{cue}/playhead").one(),
    Form::edits("insert", &[Lead("insert", "in.insert"), Type, May(&[Place])], Act::Insert),
    Form::edits("paste", &[Word("paste"), May(&[Linked, Place])], Act::Paste),
    Form::program("undo", &[Word("undo"), Count], Act::Undo).not_in_show_mode(),
    Form::program("redo", &[Word("redo"), Count], Act::Redo).not_in_show_mode(),
    // Of other things.
    Form::plays("stopwatch.start", &[STOPWATCH, Watch, Word("start")], WATCH_START),
    Form::plays("stopwatch.stop", &[STOPWATCH, Watch, Word("stop")], WATCH_STOP),
    Form::plays("stopwatch.reset", &[STOPWATCH, Watch, Word("reset")], WATCH_RESET),
    Form::plays("stopwatch.restart", &[STOPWATCH, Watch, Word("restart")], WATCH_RESTART),
    Form::plays("bus.live", &[BUS, Bus, Word("live"), Settings(Verb::BusLive), May(&[Over])], Act::BusLive),
    Form::plays("bus.mute", &[BUS, Bus, Word("mute"), Mute], Act::BusMute),
    Form::plays("bus.reset", &[BUS, Bus, Word("reset")], Act::BusReset),
    Form::edits("bus.set", &[BUS, Bus, Word("set"), Settings(Verb::BusSet)], Act::BusSet),
    Form::edits("bus.add", &[BUS, Bus, Word("add"), Settings(Verb::BusAdd)], Act::BusSet),
    Form::edits("bus.remove", &[BUS, Bus, Word("remove"), Settings(Verb::BusRemove)], Act::BusSet),
    Form::osc("board.fade", &[BOARD, Word("fade")], "board/fade"),
    Form::osc("board.stop", &[BOARD, Word("stop")], "board/stop"),
    Form::program("page.open", &[PAGE, Page, Word("open")], Act::OpenPage),
    Form::osc("preview.stop", &[PREVIEW, Word("stop")], "preview/stop"),
    Form::program("show.save", &[SHOW, Word("save")], Act::Ui(Ui::Save)),
    Form::program("show.save_as", &[SHOW, Word("save-as")], Act::Ui(Ui::SaveAs)).not_in_show_mode(),
    Form::program("show.new", &[SHOW, Word("new")], Act::Ui(Ui::New)),
    Form::program("show.open", &[SHOW, Word("open")], Act::Ui(Ui::Open)),
    Form::program("show.close", &[SHOW, Word("close")], Act::Ui(Ui::Close)),
    Form::osc("show.reset", &[SHOW, Word("reset")], "reset"),
    Form::osc("show.revert", &[SHOW, Word("revert")], "reset/edits"),
    Form::edits("show.renumber", &[SHOW, Word("renumber")], Act::Renumber),
    Form::program("show.set", &[SHOW, Word("set"), Modes], Act::Modes),
    Form::program("panel.open", &[PANEL, Panel, Word("open")], Act::Panel(Switch::On)),
    Form::program("panel.close", &[PANEL, Panel, Word("close")], Act::Panel(Switch::Off)),
    Form::program("panel.toggle", &[PANEL, Panel, Word("toggle")], Act::Panel(Switch::Toggle)),
    Form::program("groups.open", &[GROUPS, Word("open")], Act::Ui(Ui::Groups(true))),
    Form::program("groups.close", &[GROUPS, Word("close")], Act::Ui(Ui::Groups(false))),
    Form::program("settings.open", &[SETTINGS, Word("open")], Act::Ui(Ui::Settings)),
    Form::program(
        "settings.busses",
        &[SETTINGS, Lead("busses", "in.settings.busses"), Word("open")],
        Act::Ui(Ui::Busses),
    )
    .not_in_show_mode(),
    Form::program(
        "settings.output_routing",
        &[SETTINGS, Lead("output-routing", "in.settings.output_routing"), Word("open")],
        Act::Ui(Ui::OutputRouting),
    ),
    Form::program(
        "settings.inputs",
        &[SETTINGS, Lead("inputs", "in.settings.inputs"), Word("open")],
        Act::Ui(Ui::Inputs),
    )
    .not_in_show_mode(),
    Form::program(
        "settings.input_routing",
        &[SETTINGS, Lead("input-routing", "in.settings.input_routing"), Word("open")],
        Act::Ui(Ui::InputRouting),
    ),
    Form::program(
        "settings.devices",
        &[SETTINGS, Lead("devices", "in.settings.devices"), Word("open")],
        Act::Ui(Ui::Devices),
    )
    .not_in_show_mode(),
    Form::program(
        "settings.stopwatches",
        &[SETTINGS, Lead("stopwatches", "in.settings.stopwatches"), Word("open")],
        Act::Ui(Ui::Stopwatches),
    )
    .not_in_show_mode(),
    Form::program(
        "fullscreen",
        &[Lead("fullscreen", "in.fullscreen"), Word("toggle")],
        Act::Ui(Ui::FullScreen),
    ),
    Form::program("find", &[Word("find")], Act::Ui(Ui::Find)),
    Form::program("clear", &[Word("clear")], Act::Ui(Ui::Clear)),
    Form::program("help", &[Word("help"), Topic], Act::Help),
];

const SELECT_TARGETS: Act = Act::Ui(Ui::SelectTargets);
const WATCH_START: Act = Act::Stopwatch(StopwatchAction::Start);
const WATCH_STOP: Act = Act::Stopwatch(StopwatchAction::Stop);
const WATCH_RESET: Act = Act::Stopwatch(StopwatchAction::Reset);
const WATCH_RESTART: Act = Act::Stopwatch(StopwatchAction::Restart);

/// The types of cues `insert` adds, each with its key.
pub(super) const TYPES: &[(&str, &str, NewCue)] = &[
    ("sound", "insert.sound", NewCue::Sounds),
    ("playlist", "insert.playlist", NewCue::Playlist),
    ("live", "insert.live", NewCue::Live),
    ("timecode", "insert.timecode", NewCue::Timecode),
    ("group", "insert.group", NewCue::Group),
    ("wait", "insert.wait", NewCue::Wait),
    ("scene", "insert.scene", NewCue::Scene),
    ("goto", "insert.goto", NewCue::GoTo),
    ("osc", "insert.osc", NewCue::Osc),
    ("midi", "insert.midi", NewCue::Midi),
    ("placeholder", "insert.placeholder", NewCue::Placeholder),
    ("volume", "insert.volume", NewCue::Control(ControlKind::Volume)),
    ("pan", "insert.pan", NewCue::Control(ControlKind::Pan)),
    ("rate", "insert.rate", NewCue::Control(ControlKind::Rate)),
    ("position", "insert.position", NewCue::Control(ControlKind::Position)),
    ("start", "insert.start", NewCue::Control(ControlKind::StartStop)),
    ("pause", "insert.pause", NewCue::Control(ControlKind::Pause)),
    ("exit-loop", "insert.exit_loop", NewCue::Control(ControlKind::ExitLoop)),
    ("reset", "insert.reset", NewCue::Control(ControlKind::Reset)),
    ("stopwatch", "insert.stopwatch", NewCue::Control(ControlKind::Stopwatch)),
    ("effects", "insert.effects", NewCue::Control(ControlKind::Effect)),
    ("library", "insert.library", NewCue::Library),
];

/// The panels, each by the key action that shows or hides it.
pub(super) const PANELS: &[(&str, ControlAction)] = &[
    ("transport", ControlAction::ToggleTransport),
    ("cues", ControlAction::ToggleCues),
    ("running", ControlAction::ToggleActive),
    ("inspector", ControlAction::ToggleInspector),
    ("playhead", ControlAction::TogglePlayhead),
    ("stopwatches", ControlAction::ToggleStopwatches),
    ("soundboard", ControlAction::ToggleSoundboard),
    ("mixer", ControlAction::ToggleMixer),
    ("commands", ControlAction::ToggleCommands),
];

/// `word` in lower case and without the hyphens inside it, which do not matter.
pub(super) fn squash(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let letter = |at: Option<usize>| at.and_then(|at| chars.get(at)).is_some_and(|c| c.is_alphanumeric());
    let inside = |at: usize| letter(at.checked_sub(1)) && letter(Some(at + 1));
    let kept = chars.iter().enumerate().filter(|(at, c)| **c != '-' || !inside(*at)).map(|(_, c)| c);
    kept.collect::<String>().to_lowercase()
}

/// Whether `squashed` ([`squash`]) is `word` of the grammar. Asked for every word at every place, so it allocates nothing.
pub(super) fn is_word(word: &str, squashed: &str) -> bool {
    let kept = word.bytes().enumerate().filter(|(at, byte)| *byte != b'-' || *at == 0);
    kept.map(|(_, byte)| byte).eq(squashed.bytes())
}

/// All commands, in the place of a topic.
pub(super) const ALL: &str = "all";
/// How cues and values are typed, in the place of a topic.
pub(super) const SYNTAX_TOPIC: &str = "syntax";

/// What `help` lists, each with its key: the topics of the commands ([`Form::topic`]), [`SYNTAX`] and [`ALL`].
pub(super) const TOPICS: &[(&str, &str)] = &[
    ("playback", "topic.playback"),
    ("levels", "topic.levels"),
    ("properties", "topic.properties"),
    ("editing", "topic.editing"),
    ("program", "topic.program"),
    (SYNTAX_TOPIC, "topic.syntax"),
    (ALL, "topic.all"),
];

/// How cues and values are typed: the word it is found by, an example and its key.
pub(super) const SYNTAX: &[(&str, &str, &str)] = &[
    ("cue", "cue 12", "syntax.cue"),
    ("thru", "cue 1 thru 5", "syntax.thru"),
    ("+", "cue 1 + 3", "syntax.plus"),
    ("-", "cue 1 thru 5 - 3", "syntax.minus"),
    ("*", "cue 2*", "syntax.pattern"),
    ("selected", "selected", "syntax.selected"),
    ("playhead", "playhead", "syntax.playhead"),
    ("running", "running", "syntax.running"),
    ("item", "cue 8 item 3 thru 5", "syntax.item"),
    ("after", "insert wait after cue 5", "syntax.after"),
    ("before", "insert wait before", "syntax.before"),
    ("by", "set volume by -3", "syntax.by"),
    ("over", "running live volume -6 over 3", "syntax.over"),
    ("at", "cue 12 start at 1:30", "syntax.at"),
    ("and", "cue 1 set volume 5 and pan -10", "syntax.and"),
    ("none", "cue 1 set notes none", "syntax.none"),
    ("toggle", "cue 1 thru 5 flag toggle", "syntax.toggle"),
    ("", "cue 1 jump to 1:02:03", "syntax.time"),
    ("", "cue 1 set title \"Heavy rain\"", "syntax.quotes"),
    ("", "/cue/1/start", "syntax.osc"),
];

/// What can be explained, as `typed` means it: a topic, a property, a word of the commands or a part of the syntax.
pub(super) fn explained(typed: &str) -> Option<&'static str> {
    let typed = squash(typed);
    let topics = TOPICS.iter().map(|(topic, _)| *topic);
    let fields = Verb::Set.fields().map(Field::name);
    let words = FORMS.iter().flat_map(Form::words).chain(TYPES.iter().map(|(word, ..)| *word));
    let syntax = SYNTAX.iter().map(|(word, ..)| *word);
    let mut known = topics.chain(fields).chain(words).chain(syntax).filter(|word| !word.is_empty());
    known.find(|word| squash(word) == typed)
}

/// Every key a word can be suggested or a command be named with: the commands', those of words others follow, those of
/// the words in a value, and those `help` lists besides.
pub fn keys() -> impl Iterator<Item = &'static str> {
    const SHARED: &[&str] = &[
        "cue",
        "item",
        "thru",
        "plus",
        "minus",
        "and",
        "over",
        "at",
        "at.level",
        "mute.on",
        "mute.off",
        "mute.toggle",
        "linked",
        "after",
        "before",
        "by",
        "to",
        "jump.by",
        "jump.mark",
        "jump.next",
        "jump.previous",
        "jump.end",
        "jump.next_item",
        "page.next",
        "page.previous",
        "mode",
        "mode.show",
        "mode.edit",
        "mode.toggle",
        "locked",
        "locked.on",
        "locked.off",
        "locked.toggle",
        "link.to",
        "effect.band",
    ];
    let leads = FORMS.iter().flat_map(|form| form.parts).filter_map(|part| match part {
        Lead(_, key) => Some(*key),
        _ => None,
    });
    let mut seen = std::collections::HashSet::new();
    let leads: Vec<&str> = leads.filter(|key| seen.insert(*key)).collect();
    let listed = TOPICS.iter().map(|(_, key)| *key).chain(SYNTAX.iter().map(|(.., key)| *key));
    let types = TYPES.iter().map(|(_, key, _)| *key);
    FORMS.iter().map(|form| form.key).chain(SHARED.iter().copied()).chain(leads).chain(types).chain(listed)
}
