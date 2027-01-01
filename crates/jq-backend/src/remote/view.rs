//! What the remote page gets of the show and of its state: only what it
//! shows, whatever the program's own [`ShowView`] and [`RuntimeState`] hold.
//! So no paths (a file not even by name), no device names or addresses, no
//! layout and no settings but the few the page goes by. Its types mirror
//! these in `remote/src/lib/api.ts`.
//!
//! Every role gets the same but for the soundboard's buttons (`Soundboard`):
//! a device that only watches has the same panels, whose buttons (with their
//! keys and times) only do nothing, and no soundboard.

use std::collections::HashMap;

use jq_core::keys::KeyBinding;
use jq_core::{
    EscapeMode, FollowState, LocalSettings, PassState, RedundancyRole, StopwatchState, WaitingState,
};
use jq_show::{
    BoardAction, BoardButton, ButtonContent, ButtonId, Cell, CueId, CueKind, EffectRef, ExitMode, Follow,
    GroupMode, LevelLimits, LoopLevel, MscCommand, PageId, PauseAction, PositionTo, Repeat, StartStopAction,
    Stopwatch, StopwatchAction, Targets, TimecodeStart, Vamp, VolumeAction,
};
use serde::Serialize;

use super::protocol::REMOTE_ACTIONS;
use crate::backend::{self, RuntimeState};
use crate::redundancy::Phase;
use crate::session::{self, ImportState, ShowView};

/// The `show` event and the answer to `get_show`.
#[derive(Serialize)]
pub struct ShowEvent<'a> {
    revision: u64,
    /// `None` while no show is open.
    view: Option<View<'a>>,
}

#[derive(Serialize)]
struct View<'a> {
    name: &'a str,
    show: Show<'a>,
    settings: Settings<'a>,
    cue_info: HashMap<CueId, CueInfo>,
}

#[derive(Serialize)]
struct Show<'a> {
    busses: Vec<Bus<'a>>,
    level_limits: LevelLimits,
    devices: Vec<Device<'a>>,
    stopwatches: &'a [Stopwatch],
    cues: Vec<Cue<'a>>,
    board: Vec<BoardPage<'a>>,
    triggered: Vec<Triggered<'a>>,
    /// Only for a device that operates, and only where there is a button.
    #[serde(skip_serializing_if = "Option::is_none")]
    soundboard: Option<Soundboard<'a>>,
}

#[derive(Serialize)]
struct Bus<'a> {
    id: &'a str,
    name: &'a str,
}

/// A soundboard page: the cues its buttons have of their own, shown while they run.
#[derive(Serialize)]
struct BoardPage<'a> {
    name: &'a str,
    cues: Vec<Cue<'a>>,
}

/// A cue that a trigger of the cue `of` has of its own, shown while it runs.
#[derive(Serialize)]
struct Triggered<'a> {
    of: CueId,
    cue: Cue<'a>,
}

/// The soundboard to operate.
#[derive(Serialize)]
struct Soundboard<'a> {
    /// The show's id, by which a device keeps its own arrangement.
    show: uuid::Uuid,
    pages: Vec<ButtonPage<'a>>,
}

#[derive(Serialize)]
struct ButtonPage<'a> {
    id: PageId,
    name: &'a str,
    color: Option<&'a str>,
    columns: u8,
    rows: u8,
    buttons: Vec<Button<'a>>,
}

#[derive(Serialize)]
struct Button<'a> {
    id: ButtonId,
    #[serde(flatten)]
    cell: Cell,
    /// Instead of the cue's title and color, or the action's name.
    label: Option<&'a str>,
    color: Option<&'a str>,
    #[serde(flatten)]
    does: Does,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Does {
    /// Starts the cue it has of its own.
    Cue(CueId),
    /// Starts this one of the list.
    Link(CueId),
    Action(BoardAction),
}

/// A network device by its name; where it is stays here.
#[derive(Serialize)]
struct Device<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
struct Settings<'a> {
    fade_all: f64,
    jump_back: f64,
    jump_forward: f64,
    jump_end: f64,
    end_warning: f64,
    go_resets_at_end: bool,
    escape: EscapeMode,
    /// Those of [`REMOTE_ACTIONS`], the only ones the page carries out.
    keys: Vec<&'a KeyBinding>,
}

#[derive(Serialize)]
struct CueInfo {
    /// The length of a sound cue's time line (its parts end to end, else
    /// its file), which its start, end and vamps count in.
    file_duration: Option<f64>,
    duration: Option<f64>,
    missing: bool,
    probing: bool,
    importing: bool,
    target_missing: bool,
    /// Something keeps the cue from playing as set; what it is, the program
    /// says.
    warning: bool,
}

#[derive(Serialize)]
struct Cue<'a> {
    id: CueId,
    number: &'a str,
    title: &'a str,
    script_ref: &'a str,
    notes: &'a str,
    color: Option<&'a str>,
    /// The show passes over it.
    disarmed: bool,
    follow: &'a Follow,
    #[serde(flatten)]
    kind: Kind<'a>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Kind<'a> {
    Sound {
        /// It has no file yet.
        placeholder: bool,
        start: f64,
        end: Option<f64>,
        #[serde(rename = "loop")]
        loop_mode: Repeat,
        vamps: &'a [Vamp],
        fade_in: f64,
        fade_out: f64,
        end_fade: bool,
        rate: f64,
        transpose: f64,
    },
    Live {
        /// Nothing: until it is stopped.
        duration: Option<f64>,
        fade_in: f64,
        /// Of the fade before its end, 0 without one.
        fade_out: f64,
    },
    Timecode {
        /// The address it starts at; nothing: it sends the time of day.
        start: Option<String>,
        /// Nothing: until it is stopped.
        duration: Option<f64>,
    },
    Playlist {
        /// How many.
        items: usize,
        fade_in: f64,
        #[serde(rename = "loop")]
        looping: bool,
        rate: f64,
        transpose: f64,
    },
    Group {
        mode: GroupMode,
        cues: Vec<Cue<'a>>,
    },
    Wait {
        duration: f64,
    },
    Osc {
        device: Option<&'a str>,
        /// Of the first message.
        address: Option<&'a str>,
    },
    Midi {
        messages: Vec<MidiMessage<'a>>,
    },
    #[serde(rename = "goto")]
    GoTo {
        target: Option<CueId>,
        start: bool,
    },
    Scene,
    StartStop {
        targets: &'a Targets,
        action: StartStopAction,
        from: Option<f64>,
    },
    Pause {
        targets: &'a Targets,
        action: PauseAction,
    },
    Volume {
        targets: &'a Targets,
        action: VolumeAction,
        /// Nothing where it leaves the level of its targets alone.
        volume_db: Option<f64>,
        /// It fades only `sends`.
        keep_level: bool,
        sends: Vec<Send<'a>>,
        duration: Option<f64>,
    },
    Pan {
        targets: &'a Targets,
        pan: f64,
        relative: bool,
        duration: f64,
    },
    Rate {
        targets: &'a Targets,
        rate: Option<f64>,
        transpose: Option<f64>,
        relative: bool,
        duration: f64,
    },
    Position {
        targets: &'a Targets,
        to: &'a PositionTo,
    },
    ExitLoop {
        targets: &'a Targets,
        mode: ExitMode,
        level: LoopLevel,
    },
    Effect {
        targets: &'a Targets,
        /// Those it changes.
        effects: Vec<EffectRef>,
        duration: f64,
    },
    Reset {
        targets: &'a Targets,
        duration: f64,
    },
    Stopwatch {
        stopwatch: Option<&'a str>,
        action: StopwatchAction,
    },
}

/// A send that a volume cue fades to a level or by a step.
#[derive(Serialize)]
struct Send<'a> {
    bus: &'a str,
    level_db: f64,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MidiMessage<'a> {
    ProgramChange { channel: u8, program: u8 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    NoteOn { channel: u8, note: u8 },
    NoteOff { channel: u8, note: u8 },
    Msc { command: MscCommand, cue: &'a str },
}

impl<'a> ShowEvent<'a> {
    /// `operates`: for a device that does.
    pub fn of(event: &'a backend::ShowEvent, operates: bool) -> Self {
        Self { revision: event.revision, view: event.view.as_deref().map(|view| View::of(view, operates)) }
    }
}

/// Whether the show has a soundboard button, so that a device that operates gets more than one that watches.
pub fn has_board(event: &backend::ShowEvent) -> bool {
    event.view.as_deref().is_some_and(|view| view.show.buttons().next().is_some())
}

impl<'a> View<'a> {
    fn of(view: &'a ShowView, operates: bool) -> Self {
        Self {
            name: &view.name,
            show: Show::of(&view.show, operates),
            settings: Settings::of(&view.settings),
            cue_info: view.cue_info.iter().map(|(id, info)| (*id, CueInfo::of(info))).collect(),
        }
    }
}

impl<'a> Show<'a> {
    fn of(show: &'a jq_show::Show, operates: bool) -> Self {
        Self {
            busses: show.busses.iter().map(|bus| Bus { id: &bus.id, name: &bus.name }).collect(),
            level_limits: show.level_limits,
            devices: show.devices.iter().map(|d| Device { id: &d.id, name: &d.name }).collect(),
            stopwatches: &show.stopwatches,
            cues: Cue::all(&show.cues),
            board: show
                .soundboard
                .iter()
                .map(|page| BoardPage {
                    name: &page.name,
                    cues: page.buttons.iter().filter_map(|button| button.own_cue()).map(Cue::of).collect(),
                })
                .filter(|page| !page.cues.is_empty())
                .collect(),
            triggered: show
                .own_cues()
                .into_iter()
                .filter_map(|cue| Some(Triggered { of: show.own_place(cue.id)?.of.id, cue: Cue::of(cue) }))
                .collect(),
            soundboard: (operates && show.buttons().next().is_some()).then(|| Soundboard::of(show)),
        }
    }
}

impl<'a> Soundboard<'a> {
    fn of(show: &'a jq_show::Show) -> Self {
        let page = |page: &'a jq_show::BoardPage| ButtonPage {
            id: page.id,
            name: &page.name,
            color: page.color.as_deref(),
            columns: page.columns,
            rows: page.rows,
            buttons: page.buttons.iter().map(Button::of).collect(),
        };
        Self { show: show.id, pages: show.soundboard.iter().map(page).collect() }
    }
}

impl<'a> Button<'a> {
    fn of(button: &'a BoardButton) -> Self {
        let (label, color, does) = match &button.content {
            ButtonContent::Cue(cue) => (None, None, Does::Cue(cue.id)),
            ButtonContent::Link(link) => (link.label.as_deref(), link.color.as_deref(), Does::Link(link.cue)),
            ButtonContent::Action(action) => {
                (action.label.as_deref(), action.color.as_deref(), Does::Action(action.action))
            }
        };
        Self { id: button.id, cell: button.cell, label, color, does }
    }
}

impl<'a> Settings<'a> {
    fn of(settings: &'a LocalSettings) -> Self {
        Self {
            fade_all: settings.fade_all,
            jump_back: settings.jump_back,
            jump_forward: settings.jump_forward,
            jump_end: settings.jump_end,
            end_warning: settings.end_warning,
            go_resets_at_end: settings.go_resets_at_end,
            escape: settings.escape,
            keys: settings.keys.iter().filter(|key| REMOTE_ACTIONS.contains(&key.action)).collect(),
        }
    }
}

impl CueInfo {
    fn of(info: &session::CueInfo) -> Self {
        Self {
            file_duration: info.cue_length.or(info.file_duration),
            duration: info.duration,
            missing: info.missing,
            probing: info.probing,
            importing: info.importing,
            target_missing: info.target_missing,
            warning: info.missing
                || !info.timing.is_empty()
                || !info.problems.is_empty()
                || info.case_mismatch.is_some()
                || info.level_silenced
                || info.level_capped,
        }
    }
}

impl<'a> Cue<'a> {
    fn all(cues: &'a [jq_show::Cue]) -> Vec<Self> {
        cues.iter().map(Self::of).collect()
    }

    fn of(cue: &'a jq_show::Cue) -> Self {
        Self {
            id: cue.id,
            number: &cue.number,
            title: &cue.title,
            script_ref: &cue.script_ref,
            notes: &cue.notes,
            color: cue.color.as_deref(),
            disarmed: cue.disarmed,
            follow: &cue.follow,
            kind: Kind::of(&cue.kind),
        }
    }
}

impl<'a> Kind<'a> {
    fn of(kind: &'a CueKind) -> Self {
        match kind {
            CueKind::Sound(sound) => Self::Sound {
                placeholder: sound.is_placeholder(),
                start: sound.start,
                end: sound.end,
                loop_mode: sound.loop_mode,
                vamps: &sound.vamps,
                fade_in: sound.fade_in,
                fade_out: sound.fade_out,
                end_fade: sound.end_fade,
                rate: sound.speed.rate,
                transpose: sound.speed.transpose,
            },
            CueKind::Live(live) => {
                Self::Live { duration: live.length(), fade_in: live.fade_in, fade_out: live.end_fade_secs() }
            }
            CueKind::Timecode(timecode) => Self::Timecode {
                start: match timecode.start {
                    TimecodeStart::At(address) => Some(address.to_string()),
                    TimecodeStart::TimeOfDay => None,
                },
                duration: timecode.length(),
            },
            CueKind::Playlist(list) => Self::Playlist {
                items: list.items.len(),
                fade_in: list.fade_in,
                looping: list.looping,
                rate: list.speed.rate,
                transpose: list.speed.transpose,
            },
            CueKind::Group(group) => Self::Group { mode: group.mode, cues: Cue::all(&group.cues) },
            CueKind::Wait(wait) => Self::Wait { duration: wait.duration },
            CueKind::Osc(osc) => Self::Osc {
                device: osc.device.as_deref(),
                address: osc.messages.first().map(|message| message.address.as_str()),
            },
            CueKind::Midi(midi) => {
                Self::Midi { messages: midi.messages.iter().map(MidiMessage::of).collect() }
            }
            CueKind::GoTo(goto) => Self::GoTo { target: goto.target, start: goto.start },
            CueKind::Scene(_) => Self::Scene,
            CueKind::StartStop(cue) => {
                Self::StartStop { targets: &cue.targets, action: cue.action, from: cue.from }
            }
            CueKind::Pause(cue) => Self::Pause { targets: &cue.targets, action: cue.action },
            CueKind::Volume(cue) => {
                let keep_level = !cue.fades_level() && cue.fades_bus().is_none();
                let sends = cue.faded_sends().iter();
                Self::Volume {
                    targets: &cue.targets,
                    action: cue.action,
                    volume_db: cue.volume_db.filter(|_| !keep_level),
                    keep_level,
                    sends: sends.map(|send| Send { bus: &send.bus, level_db: send.level_db }).collect(),
                    duration: cue.duration,
                }
            }
            CueKind::Pan(cue) => Self::Pan {
                targets: &cue.targets,
                pan: cue.pan,
                relative: cue.relative,
                duration: cue.duration,
            },
            CueKind::Rate(cue) => Self::Rate {
                targets: &cue.targets,
                rate: cue.rate,
                transpose: cue.transpose,
                relative: cue.relative,
                duration: cue.duration,
            },
            CueKind::Position(cue) => Self::Position { targets: &cue.targets, to: &cue.to },
            CueKind::ExitLoop(cue) => {
                Self::ExitLoop { targets: &cue.targets, mode: cue.exit.mode, level: cue.exit.level }
            }
            CueKind::Effect(cue) => {
                let effects = cue.included().into_iter().map(|(name, _)| name).collect();
                Self::Effect { targets: &cue.targets, effects, duration: cue.duration }
            }
            CueKind::Reset(cue) => Self::Reset { targets: &cue.targets, duration: cue.duration },
            CueKind::Stopwatch(cue) => {
                Self::Stopwatch { stopwatch: cue.stopwatch.as_deref(), action: cue.action }
            }
        }
    }
}

impl<'a> MidiMessage<'a> {
    fn of(message: &'a jq_show::MidiMessage) -> Self {
        use jq_show::MidiMessage as M;
        match message {
            M::ProgramChange { channel, program } => {
                Self::ProgramChange { channel: *channel, program: *program }
            }
            M::ControlChange { channel, controller, value } => {
                Self::ControlChange { channel: *channel, controller: *controller, value: *value }
            }
            M::NoteOn { channel, note, velocity: _ } => Self::NoteOn { channel: *channel, note: *note },
            M::NoteOff { channel, note } => Self::NoteOff { channel: *channel, note: *note },
            M::Msc { command, cue, device: _, list: _ } => Self::Msc { command: *command, cue },
        }
    }
}

/// The `state` event.
#[derive(Serialize)]
pub struct State<'a> {
    playhead: Option<CueId>,
    playhead_armed: bool,
    go_rejected: u32,
    any_paused: bool,
    active: Vec<Active>,
    waiting: &'a [WaitingState],
    fading: Vec<Fading>,
    gaps: Vec<Gap>,
    following: &'a [FollowState],
    stopwatches: &'a [StopwatchState],
    /// The sound cues whose file is being copied.
    imports: Vec<Import>,
    /// No preview on the device now: cues run.
    preview_busy: bool,
    /// The soundboard page open in the program, for a device that follows it.
    page: Option<PageId>,
    /// Why no device operates the show here, although it may.
    standby: Option<Standby>,
    /// The name of this computer while there is a second one, so that nobody operates the wrong one.
    computer: Option<&'a str>,
}

/// This computer has the same show as another one, which is operated.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Standby {
    Backup,
    /// The primary, after the backup has taken over.
    StoodDown,
}

#[derive(Serialize)]
struct Active {
    cue: CueId,
    elapsed: f64,
    remaining: Option<f64>,
    progress: f32,
    level_db: f32,
    pan: f32,
    rate: f32,
    transpose: f32,
    looping: bool,
    item: Option<Item>,
    has_next: bool,
    pass: Option<PassState>,
    loop_gap: Option<LoopGap>,
    paused: bool,
    loading: bool,
    fading_out: Option<jq_core::FadeOut>,
    /// A live cue that should be heard, but its input is not.
    dry: bool,
}

#[derive(Serialize)]
struct Item {
    index: usize,
    count: usize,
}

#[derive(Serialize)]
struct LoopGap {
    remaining: f64,
    progress: f32,
}

#[derive(Serialize)]
struct Fading {
    cue: CueId,
    elapsed: f64,
    remaining: f64,
    progress: f32,
    paused: bool,
}

#[derive(Serialize)]
struct Gap {
    cue: CueId,
    remaining: f64,
    next: Item,
    paused: bool,
}

#[derive(Serialize)]
struct Import {
    cue: CueId,
    /// 0…1.
    progress: f32,
}

impl<'a> State<'a> {
    /// `show`: the one the state is of.
    pub fn of(state: &'a RuntimeState, show: &jq_show::Show) -> Self {
        let run = &state.run;
        Self {
            playhead: run.playhead,
            playhead_armed: state.playhead_armed,
            preview_busy: state.preview_busy,
            page: run.page,
            standby: match state.redundancy.phase {
                Phase::Alone | Phase::Leading => None,
                Phase::Preparing | Phase::Following | Phase::OnItsOwn => Some(Standby::Backup),
                Phase::StoodDown => Some(Standby::StoodDown),
            },
            computer: (state.redundancy.role != RedundancyRole::Standalone)
                .then_some(state.redundancy.name.as_str()),
            go_rejected: run.go_rejected,
            any_paused: run.any_paused,
            active: run.active.iter().map(Active::of).collect(),
            waiting: &run.waiting,
            fading: run
                .fading
                .iter()
                .map(|f| Fading {
                    cue: f.cue,
                    elapsed: f.elapsed,
                    remaining: f.remaining,
                    progress: f.progress,
                    paused: f.paused,
                })
                .collect(),
            gaps: run
                .gaps
                .iter()
                .map(|g| Gap {
                    cue: g.cue,
                    remaining: g.remaining,
                    next: Item::of(&g.next),
                    paused: g.paused,
                })
                .collect(),
            following: &run.following,
            stopwatches: &run.stopwatches,
            imports: imports(&state.imports, show),
        }
    }
}

/// The copies by the sound cues that wait for them.
fn imports(copies: &[ImportState], show: &jq_show::Show) -> Vec<Import> {
    if copies.is_empty() {
        return Vec::new();
    }
    let copied = |cue: &jq_show::Cue| {
        let CueKind::Sound(sound) = &cue.kind else { return None };
        let copy = copies.iter().find(|copy| copy.file == sound.file)?;
        Some(Import { cue: cue.id, progress: copy.progress })
    };
    show.all().into_iter().filter_map(copied).collect()
}

impl Active {
    fn of(active: &jq_core::ActiveState) -> Self {
        Self {
            cue: active.cue,
            elapsed: active.elapsed,
            remaining: active.remaining,
            progress: active.progress,
            level_db: active.level_db,
            pan: active.pan,
            rate: active.rate,
            transpose: active.transpose,
            looping: active.looping,
            item: active.item.as_ref().map(Item::of),
            has_next: active.has_next,
            pass: active.pass,
            loop_gap: active.loop_gap.map(|g| LoopGap { remaining: g.remaining, progress: g.progress }),
            paused: active.paused,
            loading: active.loading,
            fading_out: active.fading_out,
            // A paused one is silent anyway.
            dry: !active.paused && active.live.is_some_and(|live| live.dry),
        }
    }
}

impl Item {
    fn of(item: &jq_core::ItemState) -> Self {
        Self { index: item.index, count: item.count }
    }
}

#[cfg(test)]
mod tests;
