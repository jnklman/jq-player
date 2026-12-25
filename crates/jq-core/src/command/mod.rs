//! The command line: what an operator types (`cue 1 set volume 5`). A line says who, what is done, which property, the
//! value and how: `cue 1 thru 5 live volume by -3 and pan -10 over 2`. It is read by [`parse()`], and
//! [`Command::check`] says what it would do at the moment: the UI shows that while it is typed, the show thread does it.
//! [`complete()`] says what can come next, [`corrections()`] what a wrong line was probably meant to be. The commands
//! themselves are one table (`grammar.rs`), the properties of a cue another (`setting.rs`).
//!
//! `set`, `add` and `remove` write the show, `live` changes only what plays, as OSC does. What plays goes the way of the
//! OSC messages that do the same; the rest is an [`Edit`], and what only the UI can do one kind of it ([`Ui`]).

mod complete;
mod fix;
mod grammar;
mod parse;
mod pick;
mod setting;
mod value;

use jq_show::{Bus, ControlKind, Cue, CueId, CueKind, Effect, EffectType, LevelLimits, PlaylistCue, Show};
use rosc::OscType;

pub use complete::{Completion, Meaning, Suggestion, complete};
pub use fix::corrections;
pub use grammar::keys;
use grammar::{ALL, Act, FORMS, Form, Opt, Part, SYNTAX, SYNTAX_TOPIC, TOPICS, TYPES};
pub use parse::parse;
use parse::{ModeSetting, PageName, Typed, tokens, walk};
use pick::Pick;
use setting::Verb;
pub use setting::{
    ChainPart, Change, DOMAINS, Field, Given, Kind, Leap, Lengths, LibraryChain, LibraryCurve, READY, SHAPES,
    SendTo, Setting, changed, now,
};

pub use crate::effects::typed::EffectPart;
use crate::keys::ControlAction;
use crate::osc::{self, Incoming, Named, page_named};
use crate::runner::{Action, Control, stopwatch_named};

/// The longest time that can be typed, or reached by steps: 100 hours.
pub const MAX_SECS: f64 = 360_000.0;

/// A line that was understood.
#[derive(Clone, Debug)]
pub struct Command(What);

#[derive(Clone, Debug)]
enum What {
    Osc(osc::Message),
    Form { form: &'static Form, typed: Box<Typed> },
}

/// What has to be typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// What to do: a word of the commands.
    Action,
    /// A cue's number.
    Cue,
    /// The number of an item of a playlist.
    Item,
    /// `after` or `before`, and what.
    Place,
    ItemPlace,
    Property,
    /// What a property is to be, whichever it is.
    AnyValue,
    Value(Field),
    /// By how much.
    Step(Field),
    /// Seconds.
    Time,
    Jump,
    Mark,
    /// What becomes of a flag, or its note.
    Flag,
    /// `mode` or `locked`, and what they are to be.
    Mode,
    /// A bus's name.
    Bus,
    /// At which level a cue goes to a bus; of a volume cue, the level there it fades to, or the step.
    SendLevel,
    /// What becomes of a bus's mute.
    Mute,
    /// Which band of an equalizer.
    Band,
    Watch,
    Page,
    Panel,
    /// Of a new cue.
    Type,
    /// How many times.
    Count,
    /// A word of the commands.
    Topic,
}

/// Why a line does nothing; worded by the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Incomplete {
        expects: Expect,
    },
    /// No command has this word there; `similar` is probably meant.
    Unknown {
        word: String,
        similar: Option<&'static str>,
    },
    /// A word that is not what has to stand there.
    Value {
        word: String,
        expects: Expect,
    },
    /// The command was over before this word.
    Unexpected {
        word: String,
    },
    /// What plays cues has to say which.
    WithoutCue {
        verb: &'static str,
    },
    /// A cue's number without `cue` before it.
    NeedsCue {
        word: String,
    },
    /// `cue` is said once, before the first number.
    CueTwice,
    /// `selected` and the like after `cue`.
    StandsAlone {
        word: &'static str,
    },
    /// Text or a name without quotes.
    Quotes {
        word: String,
    },
    /// A property is in the line twice.
    Twice {
        name: &'static str,
    },
    /// A verb after `and`, where the next property comes.
    VerbAgain {
        verb: &'static str,
    },
    /// `and` after a command, which it does not join.
    AndCommands,
    /// `and` after `over`, which goes for everything and comes last.
    OverLast,
    /// `set` takes no time.
    SetOver,
    /// A sign by itself instead of `by`.
    StepSign {
        down: bool,
    },
    BelowZero,
    /// Beyond [`MAX_SECS`].
    TooLong,
    /// Nothing can follow before the start.
    BeforeStart,
    /// No MIDI message that can trigger a cue.
    NoTrigger,
    /// A number is out of a property's range.
    Bounds {
        field: Field,
        min: f64,
        max: f64,
    },
    NoCue {
        name: String,
    },
    /// Several cues in one word (`1-3`): how they are typed.
    Several {
        name: String,
        typed: String,
    },
    /// A cue's number after another, without a `+` or `thru` between them.
    AnotherCue {
        word: String,
    },
    NoneSelected,
    /// The playhead is on no cue.
    NoPlayhead,
    NoneRuns,
    /// The cue is in a group or on the soundboard, where it cannot be started by itself.
    NotListed {
        name: String,
    },
    /// Can only be done with one cue.
    OneCue {
        count: usize,
    },
    /// Can only be done with one item.
    OneItem {
        count: usize,
    },
    /// The playlist has only `count`.
    NoItem {
        item: usize,
        count: usize,
    },
    NotRunning {
        cues: Vec<CueId>,
    },
    /// None of the cues sounds.
    NoLevel,
    /// None of the cues can have this done to it.
    NotTheirs,
    /// None of the cues has this property.
    NoneHas {
        field: Field,
    },
    /// Those that have it cannot have this value.
    CannotBe {
        field: Field,
    },
    /// None of what is to be taken out of a list is in it.
    NotAmong {
        field: Field,
    },
    /// A control cue cannot act on one of the cues named.
    NoTarget,
    /// What was typed is no message of a cue of this type.
    NoMessage,
    /// None of the cues can move the fader of a bus: only volume cues do that go to a level or by a step.
    NoFader,
    /// It would take a cue off the only bus it goes to.
    LastBus,
    /// It would leave a volume cue neither the level of its targets to fade nor a bus.
    FadesNothing,
    NoBus {
        name: String,
    },
    /// No library has a curve of this name.
    NoCurve {
        name: String,
    },
    /// Several have; `typed` names one of them.
    SeveralCurves {
        name: String,
        typed: String,
    },
    /// The bus has no such effect.
    BusHasNot {
        field: Field,
    },
    /// A chain would have more effects than it can.
    TooManyEffects {
        max: usize,
    },
    /// No library has a chain of effects of this name.
    NoChain {
        name: String,
    },
    /// Several have; `typed` names one of them.
    SeveralChains {
        name: String,
        typed: String,
    },
    NoInput {
        name: String,
    },
    NoDevice {
        name: String,
    },
    NoStopwatch {
        name: String,
    },
    NoPage {
        name: String,
    },
    ClipboardEmpty,
    /// The show is not edited in show mode.
    ShowMode,
    /// The show is locked in show mode.
    ModeLocked,
    /// The ends of a range are in different lists.
    Apart {
        from: String,
        to: String,
    },
    /// Cannot be left out by itself: it is in a group that was named.
    InGroup {
        name: String,
    },
    /// All cues named were taken out again.
    NoneLeft,
    /// Another cue has this number.
    NumberTaken {
        number: String,
    },
    /// Cues cannot go next to one that moves with them.
    MoveItself,
    /// A soundboard button's own cue: commands are only for the cue list.
    OnBoard,
    NothingToUndo,
    NothingToRedo,
    /// An OSC message that does nothing.
    Osc {
        address: String,
    },
}

/// What a command depends on.
pub struct Scene<'a> {
    pub show: &'a Show,
    pub playhead: Option<CueId>,
    pub selected: &'a [CueId],
    /// The running cues in no group.
    pub active: &'a dyn Fn() -> Vec<CueId>,
    /// Whether a cue runs, or something inside it.
    pub runs: &'a dyn Fn(CueId) -> bool,
    /// The lengths of a cue's files, where they are known.
    pub lengths: Lengths<'a>,
    /// Edit mode.
    pub edit: bool,
    /// There is an edit to undo.
    pub undo: bool,
    pub redo: bool,
    /// The clipboard holds cues.
    pub clipboard: bool,
    /// Those of the cue libraries.
    pub curves: &'a [LibraryCurve],
    pub chains: &'a [LibraryChain],
}

impl Scene<'_> {
    fn named(&self) -> Named<'_> {
        Named { playhead: self.playhead, active: self.active, selected: Some(self.selected) }
    }
}

/// What a command adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewCue {
    Control(ControlKind),
    Wait,
    Group,
    Scene,
    GoTo,
    Osc,
    Midi,
    /// A live cue.
    Live,
    Placeholder,
    /// A sound cue for each file that is picked.
    Sounds,
    /// One playlist of them.
    Playlist,
    /// One from the library.
    Library,
}

/// Where new cues go: next to a cue, in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub beside: CueId,
    pub after: bool,
    /// The group `beside` is in; `None`: the main list.
    pub group: Option<CueId>,
    /// The first new cue's index there.
    pub index: usize,
}

impl Spot {
    /// After `beside` or before it; `None` for a cue on the soundboard.
    fn new(beside: CueId, after: bool, show: &Show) -> Option<Self> {
        show.index_of(show.root_of(beside))?;
        let at = show.siblings(beside)?.iter().position(|cue| cue.id == beside)?;
        let group = show.parent(beside).map(|group| group.id);
        Some(Self { beside, after, group, index: at + usize::from(after) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    /// What it is not.
    Toggle,
}

impl Switch {
    /// What becomes of `now`.
    pub fn of(self, now: bool) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
            Self::Toggle => !now,
        }
    }
}

/// What only the UI does: it has the selection, picks files and shows dialogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ui {
    /// The command's cues.
    Select,
    /// Takes them out of the selection.
    Deselect,
    SelectAll,
    SelectNone,
    /// What the cues act on.
    SelectTargets,
    /// Adds a cue there, or else after the selected one.
    Add(NewCue, Option<Spot>),
    /// Picks another file for the cue.
    File,
    /// The same for an item of the playlist, from 0.
    ItemFile(usize),
    /// Picks files to add to the playlist, there or at its end.
    AddItems(Option<usize>),
    Waveform,
    /// Shows or hides the panel of this action of the keys.
    Panel(ControlAction, Switch),
    FullScreen,
    /// Opens all groups in the list, or closes them.
    Groups(bool),
    Find,
    Settings,
    Busses,
    /// The settings of where the show's busses play on this computer.
    OutputRouting,
    Inputs,
    /// The settings of what the show's inputs are on this computer.
    InputRouting,
    Devices,
    Stopwatches,
    New,
    Open,
    Close,
    /// As the save button does: the line is free at once, and the window says when it is saved or why not.
    Save,
    SaveAs,
    /// Empties the list of the lines that were done, which are not brought back then either.
    Clear,
}

/// A step from one mode to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeStep {
    /// Into show mode or edit mode.
    Show(bool),
    /// Locks the show in show mode, or lets it out.
    Locked(bool),
}

/// What a command does that OSC has no address for.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Changes properties of the cues ([`changed`]).
    Set(Vec<Setting>),
    /// The saved level of a bus (by its id) and its effects, as far as the line is about them.
    Bus {
        bus: String,
        level_db: Option<f64>,
        effects: Option<Vec<Effect>>,
    },
    /// Puts a playlist in the place of the one with its id: its items were changed, moved or deleted.
    Items(Box<Cue>),
    Delete,
    /// The copy goes after the cue; with `at` there: where it is said, or after the last of several cues.
    Duplicate {
        linked: bool,
        at: Option<Spot>,
    },
    /// The cues take the settings of `source` and keep them in common with it.
    Link {
        source: CueId,
    },
    Unlink,
    Group,
    Ungroup,
    Copy,
    Cut,
    /// `None`: at the end of the main list.
    Paste {
        at: Option<Spot>,
        linked: bool,
    },
    /// The cues by those on the clipboard; `swap`: they are on it afterwards.
    Replace {
        swap: bool,
    },
    /// Back to the library preset the cues were made from.
    PresetReset,
    PresetDetach,
    /// Next to `beside`: into the group it is in (`None`: the main list), at `to` among the cues that stay there.
    Move {
        beside: CueId,
        after: bool,
        group: Option<CueId>,
        to: usize,
    },
    Renumber,
    /// This many edits, or as many as there are.
    Undo(u32),
    Redo(u32),
    /// One after the other.
    Modes(Vec<ModeStep>),
    Ui(Ui),
    /// Shown by the UI ([`help`]); `None`: all commands.
    Help(Option<&'static str>),
}

impl Edit {
    /// Whether it is an edit of its own in the show.
    fn changes(&self) -> bool {
        match self {
            Self::Undo(_) | Self::Redo(_) | Self::Copy | Self::Modes(_) | Self::Help(_) => false,
            Self::Ui(ui) => matches!(ui, Ui::Add(..) | Ui::File | Ui::ItemFile(_) | Ui::AddItems(_)),
            _ => true,
        }
    }

    /// Where it puts new cues, if it says so.
    pub fn spot(&self) -> Option<Spot> {
        match self {
            Self::Duplicate { at, .. } | Self::Paste { at, .. } | Self::Ui(Ui::Add(_, at)) => *at,
            _ => None,
        }
    }
}

/// What a command does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Which command it is ([`keys`]); `None`: an OSC message.
    pub key: Option<&'static str>,
    /// The cues it does it to.
    pub cues: Vec<CueId>,
    /// Those named as well that it does nothing to: they do not run, or cannot have it done to them.
    pub skipped: Vec<CueId>,
    /// Those left out of a command that plays because they make no sound.
    pub silent: Vec<CueId>,
    /// Those left out of it because it does not fit them: a live cue has no position and no loop.
    pub unfit: Vec<CueId>,
    /// The bus it does it to, as the show has it before.
    pub bus: Option<Bus>,
    /// The items of the playlist it does it to, from 0.
    pub items: Vec<usize>,
    /// The properties it changes, in the show or (`cue.live`) only as they play.
    pub changes: Vec<Change>,
    /// Seconds it takes.
    pub over: Option<f64>,
    /// Seconds in the cue at which it starts.
    pub at: Option<f64>,
    /// Where it jumps.
    pub jump: Option<Leap>,
    pub edit: Option<Edit>,
    /// `edit` is made in the show.
    pub edits: bool,
    /// A level goes only up to the show's limit, dB.
    pub limited: Option<f64>,
    /// How it is done, but for an edit.
    pub incoming: Vec<Incoming>,
}

/// What came of a command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    pub plan: Plan,
    /// The GO lockout dropped its GO.
    pub locked_out: bool,
    /// The cues that are new in the list: copies, what was pasted. Without those inside a new group.
    pub added: Vec<CueId>,
    /// The revision of the show event that has the change; 0 if nothing changed.
    pub revision: u64,
}

impl Command {
    /// What it does at the moment, or why nothing.
    pub fn check(&self, scene: &Scene) -> Result<Plan, Problem> {
        let show = scene.show;
        let (form, typed) = match &self.0 {
            What::Osc((address, args)) => {
                let incoming = osc::incoming(show, &scene.named(), address, args);
                if incoming.is_empty() {
                    return Err(Problem::Osc { address: address.clone() });
                }
                let for_editing = |one: &Incoming| match one {
                    Incoming::Arm(..) => true,
                    Incoming::Control(control) => control.is_for_editing(),
                    _ => false,
                };
                if !scene.edit && incoming.iter().any(for_editing) {
                    return Err(Problem::ShowMode);
                }
                return Ok(Plan { incoming, ..Plan::default() });
            }
            What::Form { form, typed } => (*form, typed),
        };
        if !scene.edit && form.edits {
            return Err(Problem::ShowMode);
        }
        // Of a new cue the key of its type.
        let of_type = typed.new.and_then(|new| TYPES.iter().find(|(.., other)| *other == new));
        let of_mute = typed.mute.map(|switch| match switch {
            Switch::On => "mute.on",
            Switch::Off => "mute.off",
            Switch::Toggle => "mute.toggle",
        });
        let key = of_mute.unwrap_or(of_type.map_or(form.key, |(_, key, _)| key));
        let Typed { over, at, jump, .. } = **typed;
        let mut plan = Plan { key: Some(key), over, at, jump, ..Plan::default() };
        if let Some(pick) = &typed.cues {
            plan.cues = pick.cues(scene, form.only_listed(typed))?;
            // What is done to a group as it plays is done to the cues in it already.
            if matches!(form.act, None | Some(Act::Live | Act::Jump | Act::Preview)) {
                plan.cues = show.outermost(std::mem::take(&mut plan.cues));
            }
            if (form.one || form.one_timed && typed.at.is_some()) && plan.cues.len() > 1 {
                return Err(Problem::OneCue { count: plan.cues.len() });
            }
        }
        if let Some(name) = &typed.bus {
            plan.bus = Some(setting::find_bus(show, name)?.clone());
        }
        if let (Some(Act::BusSet), Some(bus)) = (form.act, &plan.bus) {
            let (changes, after) = setting::settle_bus(&typed.settings, bus, scene)?;
            let is_level = |change: &Change| change.setting.field == Field::Volume;
            plan.limited = changes.iter().find_map(|change| change.limited);
            plan.edit = Some(Edit::Bus {
                bus: after.id,
                level_db: changes.iter().any(is_level).then_some(after.level_db),
                effects: changes.iter().any(|change| !is_level(change)).then_some(after.effects),
            });
            (plan.changes, plan.edits) = (changes, true);
            return Ok(plan);
        }
        if form.act == Some(Act::Set) {
            plan.changes = setting::settle(&typed.settings, &plan.cues, scene)?;
            plan.limited = plan.changes.iter().find_map(|change| change.limited);
            // Those that none of it is for are no cues of the line.
            let has = |cue: &CueId| plan.changes.iter().any(|change| !change.skipped.contains(cue));
            plan.cues.retain(has);
            let settings = plan.changes.iter().map(|change| change.setting.clone()).collect();
            (plan.edits, plan.edit) = (true, Some(Edit::Set(settings)));
            return Ok(plan);
        }
        if form.sounding {
            let sounds = |id: &CueId| show.cue(*id).is_some_and(Cue::accepts_control_changes);
            (plan.cues, plan.silent) = plan.cues.into_iter().partition(sounds);
            if plan.cues.is_empty() {
                return Err(Problem::NoLevel);
            }
        }
        if form.of_files {
            // Near its end one can jump in a live cue too that has an end.
            let to_end = typed.jump == Some(Leap::End);
            let fits = |id: &CueId| {
                show.cue(*id).is_some_and(|cue| plays_file(cue) || to_end && has_timed_live(cue))
            };
            (plan.cues, plan.unfit) = plan.cues.into_iter().partition(fits);
            if plan.cues.is_empty() {
                return Err(Problem::NotTheirs);
            }
        }
        if form.running {
            (plan.cues, plan.skipped) = plan.cues.into_iter().partition(|id| (scene.runs)(*id));
            if plan.cues.is_empty() {
                return Err(Problem::NotRunning { cues: plan.skipped });
            }
        }
        let Some(act) = form.act else {
            plan.incoming = message(form, typed, &plan.cues, scene);
            return Ok(plan);
        };
        if let Some(incoming) = played(act, typed, &mut plan, scene)? {
            plan.incoming = incoming;
            return Ok(plan);
        }
        if typed.cues.is_some() {
            let fits = |id: &CueId| show.cue(*id).is_some_and(|cue| act.fits(cue));
            (plan.cues, plan.skipped) = plan.cues.into_iter().partition(fits);
            if plan.cues.is_empty() {
                return Err(Problem::NotTheirs);
            }
        }
        // What is in a group goes with it, not once more by itself.
        if matches!(act, Act::Copy | Act::Cut | Act::Duplicate | Act::Replace(_) | Act::Group) {
            plan.cues = show.outermost(std::mem::take(&mut plan.cues));
        }
        let edit = match of_items(act, typed, &mut plan, scene)? {
            Some(edit) => edit,
            None => edit(act, typed, &plan.cues, scene)?,
        };
        plan.edits = edit.changes();
        plan.edit = Some(edit);
        Ok(plan)
    }
}

/// Whether `cue` plays files, or something in it: what has a position, loops and a speed. A live cue has not.
fn plays_file(cue: &Cue) -> bool {
    match &cue.kind {
        CueKind::Sound(_) | CueKind::Playlist(_) => true,
        CueKind::Group(group) => group.cues.iter().any(plays_file),
        _ => false,
    }
}

/// Whether `cue` is a live cue with a duration, or has one in it.
fn has_timed_live(cue: &Cue) -> bool {
    match &cue.kind {
        CueKind::Live(live) => live.length().is_some(),
        CueKind::Group(group) => group.cues.iter().any(has_timed_live),
        _ => false,
    }
}

/// What the OSC message of `form` does, to each of `cues` if it is one of a cue.
fn message(form: &Form, typed: &Typed, cues: &[CueId], scene: &Scene) -> Vec<Incoming> {
    let time = typed.over.or(typed.at);
    let address = if time.is_some() { form.timed } else { form.osc };
    let secs = time.unwrap_or_default().to_string();
    let parts: Vec<&str> =
        address.split('/').map(|part| if part == "{secs}" { secs.as_str() } else { part }).collect();
    let in_address = address.contains("{secs}");
    let args: Vec<OscType> = time.filter(|_| !in_address).map(OscType::Double).into_iter().collect();
    match &parts[..] {
        ["cue", "{cue}", verb @ ..] => cues.iter().filter_map(|cue| osc::on_cue(*cue, verb, &args)).collect(),
        parts => osc::on_show(scene.show, &scene.named(), parts, parts, &args).into_iter().collect(),
    }
}

/// The limit a level that is only changed as it plays would go beyond.
fn live_limit(settings: &[Setting], limits: LevelLimits) -> Option<f64> {
    settings.iter().find_map(|setting| match setting.to {
        Given::Number(db) if setting.field == Field::Volume => Some(limits.max_db).filter(|max| db > *max),
        _ => None,
    })
}

/// `settings` as they change only what plays.
fn live_changes(settings: &[Setting]) -> Vec<Change> {
    let change = |setting| Change { setting, from: None, to: None, skipped: Vec::new(), limited: None };
    settings.iter().cloned().map(change).collect()
}

/// What `act` does to what plays; `None`: it is something else.
fn played(act: Act, typed: &Typed, plan: &mut Plan, scene: &Scene) -> Result<Option<Vec<Incoming>>, Problem> {
    let show = scene.show;
    let cues = &mut plan.cues;
    Ok(Some(match act {
        Act::Live => {
            let mut incoming = Vec::new();
            plan.changes = live_changes(&typed.settings);
            for (setting, change) in typed.settings.iter().zip(&mut plan.changes) {
                let field = setting.field;
                let of_files = matches!(field, Field::Rate | Field::Transpose);
                let effect = matches!(field, Field::Effect(..));
                let has = |id: &&CueId| {
                    show.cue(**id).is_some_and(|cue| {
                        (!of_files || plays_file(cue)) && (!effect || now(field, cue, show).is_some())
                    })
                };
                let (having, others): (Vec<&CueId>, Vec<&CueId>) = cues.iter().partition(has);
                if having.is_empty() {
                    return Err(Problem::NoneHas { field });
                }
                change.skipped = others.into_iter().copied().collect();
                if let Field::Effect(effect, part) = field {
                    let Some(to) = setting::played(part, &setting.to) else { continue };
                    let fade = typed.over.unwrap_or(0.0);
                    let moved = |cue: &&CueId| Control::CueEffect { cue: **cue, effect, to, fade };
                    incoming.extend(having.iter().map(moved).map(Incoming::Control));
                    continue;
                }
                let name = field.name();
                let (value, verb) = match setting.to {
                    Given::Step(step) => (step, vec![name, "+"]),
                    Given::Number(value) => (value, vec![name]),
                    _ => continue,
                };
                let first = match value {
                    f64::NEG_INFINITY => OscType::String("-inf".to_owned()),
                    // Over OSC from -1 to 1.
                    pan if field == Field::Pan => OscType::Double(pan / 100.0),
                    value => OscType::Double(value),
                };
                let args: Vec<OscType> =
                    std::iter::once(first).chain(typed.over.map(OscType::Double)).collect();
                incoming.extend(having.iter().filter_map(|cue| osc::on_cue(**cue, &verb, &args)));
            }
            plan.limited = live_limit(&typed.settings, show.level_limits);
            incoming
        }
        Act::BusLive | Act::BusMute | Act::BusReset => {
            let Some(own) = plan.bus.clone() else { return Ok(None) };
            let bus = own.id.clone();
            let controls = match act {
                Act::BusMute => {
                    let muted = match typed.mute {
                        Some(Switch::Off) => Some(false),
                        Some(Switch::Toggle) => None,
                        Some(Switch::On) | None => Some(true),
                    };
                    vec![Control::BusMute { bus, muted }]
                }
                Act::BusReset => vec![Control::BusReset { bus: Some(bus) }],
                _ => {
                    plan.changes = live_changes(&typed.settings);
                    plan.limited = live_limit(&typed.settings, show.level_limits.of_busses());
                    let fade = typed.over.unwrap_or(0.0);
                    for Setting { field, .. } in &typed.settings {
                        if setting::now_of_bus(*field, &own, show).is_none() {
                            return Err(Problem::BusHasNot { field: *field });
                        }
                    }
                    let moved = |setting: &Setting| {
                        if let Field::Effect(effect, part) = setting.field {
                            let to = setting::played(part, &setting.to)?;
                            return Some(Control::BusEffect { bus: bus.clone(), effect, to, fade });
                        }
                        let (db, relative) = match setting.to {
                            Given::Number(db) => (db, false),
                            Given::Step(step) => (step, true),
                            _ => return None,
                        };
                        Some(Control::BusLevel { bus: bus.clone(), db, fade, relative })
                    };
                    let controls: Vec<Control> = typed.settings.iter().filter_map(moved).collect();
                    if !scene.edit && controls.iter().any(Control::is_for_editing) {
                        return Err(Problem::ShowMode);
                    }
                    controls
                }
            };
            controls.into_iter().map(Incoming::Control).collect()
        }
        Act::Jump => {
            let Some(leap) = typed.jump else { return Ok(None) };
            let jump = |cue: CueId| match (leap, setting::position(leap)) {
                (_, Some(to)) => Incoming::Control(Control::Position { cue, to }),
                (Leap::NextItem, None) => Incoming::Action(Action::NextItem(cue)),
                (_, None) => Incoming::Action(Action::JumpEnd(cue)),
            };
            cues.iter().map(|cue| jump(*cue)).collect()
        }
        // The action stops a preview that plays.
        Act::Preview => {
            let start = cues.iter().map(|cue| Action::Preview(*cue));
            std::iter::once(Action::StopPreview).chain(start).map(Incoming::Action).collect()
        }
        Act::Stopwatch(action) => {
            let name = typed.watch.clone().unwrap_or_default();
            let watch = stopwatch_named(show, &name).ok_or(Problem::NoStopwatch { name })?.id.clone();
            vec![Incoming::Control(Control::Stopwatch { watch, action })]
        }
        Act::OpenPage => vec![Incoming::Action(match &typed.page {
            Some(PageName::Next) => Action::PageNext,
            Some(PageName::Previous) => Action::PagePrev,
            Some(PageName::Named(name)) => {
                Action::OpenPage(page_named(show, name).ok_or(Problem::NoPage { name: name.clone() })?.id)
            }
            None => return Ok(None),
        })],
        _ => return Ok(None),
    }))
}

/// What `act` does to the items of the playlist that is the one cue of `plan`; `None`: it is not about items.
fn of_items(act: Act, typed: &Typed, plan: &mut Plan, scene: &Scene) -> Result<Option<Edit>, Problem> {
    let show = scene.show;
    let cue = plan.cues.first().and_then(|id| show.cue(*id));
    let Some((cue, CueKind::Playlist(playlist))) = cue.map(|cue| (cue, &cue.kind)) else { return Ok(None) };
    let count = playlist.items.len();
    let edited = |playlist: PlaylistCue| {
        Edit::Items(Box::new(Cue { kind: CueKind::Playlist(playlist), ..cue.clone() }))
    };
    // The place to move or add to, among all items.
    let place = || match typed.item_place {
        Some((_, item)) if item > count => Err(Problem::NoItem { item, count }),
        Some((after, item)) => Ok(Some(item - usize::from(!after))),
        None => Ok(None),
    };
    if act == Act::AddItems {
        return Ok(Some(Edit::Ui(Ui::AddItems(place()?))));
    }
    let Some(items) = &typed.items else { return Ok(None) };
    plan.items = pick::places(items, count)?;
    let items = &plan.items;
    let (of_those, others): (Vec<_>, Vec<_>) =
        playlist.items.iter().cloned().enumerate().partition(|(at, _)| items.contains(at));
    Ok(Some(match act {
        Act::SetItems => {
            let length = |at: usize| (scene.lengths)(cue.id, at);
            let (changes, after) = setting::settle_items(&typed.settings, playlist, items, &length)?;
            plan.changes = changes;
            edited(after)
        }
        Act::DeleteItems => {
            let left = others.into_iter().map(|(_, item)| item).collect();
            edited(PlaylistCue { items: left, ..playlist.clone() })
        }
        Act::MoveItems => {
            let to = place()?.unwrap_or(count);
            if typed.item_place.is_some_and(|(_, item)| items.contains(&(item - 1))) {
                return Err(Problem::MoveItself);
            }
            let (before, after): (Vec<_>, Vec<_>) = others.into_iter().partition(|(at, _)| *at < to);
            let moved = before.into_iter().chain(of_those).chain(after).map(|(_, item)| item).collect();
            edited(PlaylistCue { items: moved, ..playlist.clone() })
        }
        Act::ItemFile => match items[..] {
            [item] => Edit::Ui(Ui::ItemFile(item)),
            _ => return Err(Problem::OneItem { count: items.len() }),
        },
        _ => return Ok(None),
    }))
}

/// What `act` does to `cues`.
fn edit(act: Act, typed: &Typed, cues: &[CueId], scene: &Scene) -> Result<Edit, Problem> {
    let show = scene.show;
    if let Some(problem) = unavailable(act, scene) {
        return Err(problem);
    }
    // The cue others go next to, and whether after it; of several the last or the first.
    let beside = || {
        let Some((after, pick)) = &typed.place else { return Ok(None) };
        let cues = pick.cues(scene, false)?;
        Ok(if *after { cues.last() } else { cues.first() }.map(|cue| (*cue, *after)))
    };
    let spot = |cue: CueId, after: bool| Spot::new(cue, after, show).ok_or(Problem::OnBoard);
    let place = || beside()?.map(|(cue, after)| spot(cue, after)).transpose();
    Ok(match act {
        Act::Delete => Edit::Delete,
        Act::Duplicate => {
            let at = match (place()?, cues) {
                (None, [_, .., last]) => Some(spot(*last, true)?),
                (at, _) => at,
            };
            Edit::Duplicate { linked: typed.linked, at }
        }
        Act::Link => {
            let source = match typed.to.as_ref().map(|pick| pick.cues(scene, false)).transpose()?.as_deref() {
                Some([source]) => *source,
                several => return Err(Problem::OneCue { count: several.map_or(0, <[CueId]>::len) }),
            };
            if cues == [source] {
                return Err(Problem::NotTheirs);
            }
            Edit::Link { source }
        }
        Act::Unlink => Edit::Unlink,
        Act::Group => Edit::Group,
        Act::Ungroup => Edit::Ungroup,
        Act::Copy => Edit::Copy,
        Act::Cut => Edit::Cut,
        Act::Paste => {
            // Where none is named after the selected ones, as the key does.
            let after_selected =
                || Pick::selected().cues(scene, false).ok().and_then(|cues| spot(*cues.last()?, true).ok());
            Edit::Paste { at: place()?.or_else(after_selected), linked: typed.linked }
        }
        Act::Replace(swap) => Edit::Replace { swap },
        Act::PresetReset => Edit::PresetReset,
        Act::PresetDetach => Edit::PresetDetach,
        Act::Move => {
            let (cue, after) = beside()?.ok_or(Problem::MoveItself)?;
            return next_to(cue, after, cues, show);
        }
        Act::Insert => {
            let new = typed.new.unwrap_or(NewCue::Placeholder);
            let at = match beside()? {
                // Scenes are only in the main list: next to the group then.
                Some((cue, after)) if new == NewCue::Scene => Some(spot(show.root_of(cue), after)?),
                Some((cue, after)) => Some(spot(cue, after)?),
                None => None,
            };
            Edit::Ui(Ui::Add(new, at))
        }
        Act::Renumber => Edit::Renumber,
        Act::Undo => Edit::Undo(typed.count.unwrap_or(1)),
        Act::Redo => Edit::Redo(typed.count.unwrap_or(1)),
        Act::Modes => Edit::Modes(modes(&typed.modes, scene)?),
        Act::Panel(switch) => {
            Edit::Ui(Ui::Panel(typed.panel.unwrap_or(ControlAction::ToggleCommands), switch))
        }
        Act::Ui(ui) => {
            let all = typed.cues.as_ref().is_some_and(Pick::is_all);
            Edit::Ui(match ui {
                Ui::Select if all => Ui::SelectAll,
                Ui::Deselect if all => Ui::SelectNone,
                ui => ui,
            })
        }
        Act::Help => Edit::Help(typed.topic),
        // Done before this, or not about these cues.
        Act::Set
        | Act::Live
        | Act::Jump
        | Act::Preview
        | Act::Stopwatch(_)
        | Act::BusLive
        | Act::BusMute
        | Act::BusReset
        | Act::BusSet
        | Act::OpenPage
        | Act::SetItems
        | Act::DeleteItems
        | Act::MoveItems
        | Act::ItemFile
        | Act::AddItems => return Err(Problem::NotTheirs),
    })
}

/// The steps `settings` take, each from where the one before it led.
fn modes(settings: &[ModeSetting], scene: &Scene) -> Result<Vec<ModeStep>, Problem> {
    let (mut shows, mut locked) = (!scene.edit, scene.show.show_mode_locked);
    let mut steps = Vec::new();
    for setting in settings {
        steps.push(match setting {
            ModeSetting::Mode(switch) => {
                shows = switch.of(shows);
                if locked && !shows {
                    return Err(Problem::ModeLocked);
                }
                ModeStep::Show(shows)
            }
            ModeSetting::Locked(switch) => {
                locked = switch.of(locked);
                shows |= locked;
                ModeStep::Locked(locked)
            }
        });
    }
    Ok(steps)
}

/// Moves `cues` after or before `beside`.
fn next_to(beside: CueId, after: bool, cues: &[CueId], show: &Show) -> Result<Edit, Problem> {
    let inside =
        |id: CueId| cues.iter().filter_map(|cue| show.cue(*cue)).any(|c| c.descendants().contains(&id));
    let mut staying = show.siblings(beside).unwrap_or_default().iter().filter(|cue| !cues.contains(&cue.id));
    let at = staying.position(|cue| cue.id == beside).filter(|_| !inside(beside));
    let to = at.ok_or(Problem::MoveItself)? + usize::from(after);
    Ok(Edit::Move { beside, after, group: show.parent(beside).map(|group| group.id), to })
}

/// Why `act` cannot be done at the moment, whatever is typed with it.
fn unavailable(act: Act, scene: &Scene) -> Option<Problem> {
    match act {
        Act::Undo if !scene.undo => Some(Problem::NothingToUndo),
        Act::Redo if !scene.redo => Some(Problem::NothingToRedo),
        Act::Paste | Act::Replace(_) if !scene.clipboard => Some(Problem::ClipboardEmpty),
        _ => None,
    }
}

/// The property whose value comes next in a line, as it is now.
#[derive(Clone, Debug, PartialEq)]
pub struct Present {
    pub field: Field,
    pub cues: Vec<CueId>,
    /// The bus, if it is one's.
    pub bus: Option<Bus>,
    /// The items of the playlist that is the one cue, from 0.
    pub items: Vec<usize>,
    /// What plays is asked for, not the show.
    pub live: bool,
    /// What the cues have in common in the show.
    pub now: Option<Given>,
}

/// What the property whose value comes next in `line` is now; `None` if none is asked for, or no cue has it.
pub fn present(line: &str, scene: &Scene) -> Option<Present> {
    let words = tokens(line);
    let show = scene.show;
    let walks = FORMS.iter().map(|form| walk(form, &words));
    let open = |walk: parse::Walk| {
        let field = walk.typed.open.filter(|_| walk.fitted == words.len())?;
        Some((field, walk.form, walk.typed))
    };
    let (field, form, typed) = walks.filter_map(open).next()?;
    if let Some(name) = &typed.bus {
        let bus = setting::find_bus(show, name).ok()?;
        // As what stands before it in the line leaves it.
        let after = setting::settle_bus(&typed.settings, bus, scene).map(|(_, after)| after);
        let now = Some(setting::now_of_bus(field, after.as_ref().unwrap_or(bus), show)?);
        let live = form.act == Some(Act::BusLive);
        return Some(Present {
            field,
            cues: Vec::new(),
            bus: Some(bus.clone()),
            items: Vec::new(),
            live,
            now,
        });
    }
    let listed = form.only_listed(&typed);
    let cues = typed.cues?.cues(scene, listed).ok()?;
    let mut present =
        Present { field, cues, bus: None, items: Vec::new(), live: form.act == Some(Act::Live), now: None };
    let Some(items) = &typed.items else {
        // As what stands before it in the line leaves it.
        let before = setting::settle(&typed.settings, &present.cues, scene).unwrap_or_default();
        let settings: Vec<Setting> = before.into_iter().map(|change| change.setting).collect();
        let after = changed(&settings, &present.cues, show, scene.lengths);
        let cue = |id: &CueId| after.iter().find(|cue| cue.id == *id).or_else(|| show.cue(*id));
        let takers = setting::Takers::among(present.cues.iter().filter_map(cue));
        let has = |cue: &Cue| takers.has(field, cue) && now(field, cue, show).is_some();
        present.cues.retain(|id| cue(id).is_some_and(has));
        present.now = setting::shared(present.cues.iter().map(|id| now(field, cue(id)?, show)));
        return present.now.is_some().then_some(present);
    };
    let CueKind::Playlist(playlist) = &show.cue(*present.cues.first()?)?.kind else { return None };
    present.items = pick::places(items, playlist.items.len()).ok()?;
    present.now = setting::shared(present.items.iter().map(|at| setting::now_of_item(field, playlist, *at)));
    Some(present)
}

/// A part of a command as [`help`] shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Word(&'static str),
    Value(Expect),
    /// What may be left out.
    Maybe(Vec<Piece>),
}

/// What a line of [`help`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// One of [`keys`].
    Key(&'static str),
    Field(Field),
}

/// What can be typed for `field` where it has a command of its own.
fn switched(field: Field) -> Expect {
    if field == Field::Flag { Expect::Flag } else { Expect::Value(field) }
}

fn pieces(form: &Form) -> Vec<Piece> {
    let option = |opt: Opt| match opt {
        Opt::Over => vec![Piece::Word("over"), Piece::Value(Expect::Time)],
        Opt::At => vec![Piece::Word("at"), Piece::Value(Expect::Time)],
        Opt::Linked => vec![Piece::Word("linked")],
        Opt::Place => vec![Piece::Value(Expect::Place)],
        Opt::ItemPlace => vec![Piece::Value(Expect::ItemPlace)],
    };
    let cue = || Piece::Value(Expect::Cue);
    let of = |part: &Part| match *part {
        Part::Word(word) | Part::Lead(word, _) => vec![Piece::Word(word)],
        Part::Cues if form.bare() => vec![Piece::Maybe(vec![Piece::Word("cue"), cue()])],
        Part::Cues | Part::Goal => vec![Piece::Word("cue"), cue()],
        Part::To => vec![Piece::Word("to"), Piece::Word("cue"), cue()],
        Part::Items => vec![Piece::Word("item"), Piece::Value(Expect::Item)],
        Part::Watch => vec![Piece::Value(Expect::Watch)],
        Part::Bus => vec![Piece::Value(Expect::Bus)],
        Part::Mute => vec![Piece::Maybe(vec![Piece::Value(Expect::Mute)])],
        Part::Page => vec![Piece::Value(Expect::Page)],
        Part::Panel => vec![Piece::Value(Expect::Panel)],
        Part::Type => vec![Piece::Value(Expect::Type)],
        Part::Settings(Verb::BusAdd) => {
            vec![Piece::Word("effects"), Piece::Value(Expect::Value(Field::Effects))]
        }
        // Not what can be added: only effects that are there.
        Part::Settings(Verb::BusRemove) => vec![Piece::Word("effects"), Piece::Value(Expect::AnyValue)],
        Part::Settings(_) => vec![Piece::Value(Expect::Property), Piece::Value(Expect::AnyValue)],
        Part::Switch(field) => vec![Piece::Maybe(vec![Piece::Value(switched(field))])],
        Part::Modes => vec![Piece::Value(Expect::Mode)],
        Part::Jump => vec![Piece::Value(Expect::Jump)],
        Part::Count => vec![Piece::Maybe(vec![Piece::Value(Expect::Count)])],
        Part::Topic => vec![Piece::Maybe(vec![Piece::Value(Expect::Topic)])],
        Part::May(opts) => opts.iter().map(|opt| Piece::Maybe(option(*opt))).collect(),
        Part::Must(opt) => option(opt),
    };
    form.parts.iter().flat_map(of).collect()
}

/// How the parts of an effect of `kind` are set, for [`help`]; of the bands of an equalizer the first stands for all.
fn parts_of(kind: EffectType) -> impl Iterator<Item = (Vec<Piece>, About)> {
    let parts = EffectPart::all(kind, 1).into_iter().filter(|part| *part != EffectPart::Whole);
    parts.map(move |part| {
        let field = Field::Effect(jq_show::EffectRef::first(kind), part);
        let mut pieces = vec![Piece::Word("set"), Piece::Word(kind.name())];
        if part.band().is_some() {
            pieces.extend([Piece::Word("band"), Piece::Value(Expect::Band)]);
        }
        if !part.name().is_empty() {
            pieces.push(Piece::Word(part.name()));
        }
        pieces.push(Piece::Value(Expect::Value(field)));
        (pieces, About::Field(field))
    })
}

/// What `help` lists: how each is typed, and what it is about. Without a `word` the topics; for one of them its
/// commands, the properties or the syntax; for another word the commands with it, the property of that name and what it
/// means between cues and values.
pub fn help(word: Option<&str>) -> Vec<(Vec<Piece>, About)> {
    let Some(wanted) = word else {
        let topics = TOPICS
            .iter()
            .map(|(topic, key)| (vec![Piece::Word("help"), Piece::Word(topic)], About::Key(key)));
        let any = (vec![Piece::Word("help"), Piece::Value(Expect::Topic)], About::Key("help"));
        return topics.chain([any]).collect();
    };
    let all = wanted == ALL;
    let mut rows = Vec::new();
    for form in FORMS {
        if all || form.topic() == wanted || form.words().any(|word| word == wanted) {
            rows.push((pieces(form), About::Key(form.key)));
        }
    }
    for (word, key, _) in TYPES {
        if all || *word == wanted || wanted == "insert" {
            rows.push((vec![Piece::Word("insert"), Piece::Word(word)], About::Key(key)));
        }
    }
    for field in Verb::Set.fields() {
        if all || field.name() == wanted || wanted == "properties" {
            let verb = Piece::Word("set");
            let value = Piece::Value(Expect::Value(field));
            rows.push((vec![verb, Piece::Word(field.name()), value], About::Field(field)));
        }
        // Of an effect by its name also what it can be set to.
        if let Field::Effect(effect, _) = field
            && field.name() == wanted
        {
            rows.extend(parts_of(effect.kind));
        }
    }
    for (word, example, key) in SYNTAX {
        if all || wanted == SYNTAX_TOPIC || *word == wanted {
            rows.push((vec![Piece::Word(example)], About::Key(key)));
        }
    }
    rows
}

#[cfg(test)]
mod tests;
