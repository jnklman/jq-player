//! What the runner is told to do: an [`Action`] of a key, a button or a MIDI control, a [`Control`] with values.

use jq_show::{
    BoardAction, BoardButton, ButtonContent, CueId, EffectId, EffectRef, EffectValue, PageId, PositionTo,
    StopwatchAction,
};
use serde::Serialize;

/// What needs no value but a cue, a page or a time: the same for keys, MIDI, OSC, commands, buttons and the web remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "action", content = "cue", rename_all = "snake_case")]
pub enum Action {
    Go,
    StopAll,
    FadeAll,
    /// Fades out what the soundboard's buttons play of their own, over the FADE ALL time.
    FadeBoard,
    /// Stops what the soundboard's buttons play of their own at once, also what fades out or waits to start.
    StopBoard,
    /// Opens a page of the soundboard.
    OpenPage(PageId),
    PageNext,
    PagePrev,
    /// Esc: fades everything out over the panic time; a second panic while
    /// that fade runs (or a panic time of 0) stops at once.
    Panic,
    /// Back to the top for a new run: stops everything at once (what was changed live goes with it), puts the
    /// playhead on the first cue, resets the stopwatches and the busses ([`Control::BusReset`]) and opens the
    /// soundboard's first page. The preview plays on.
    ResetShow,
    /// Takes back the last GO: fades out over the panic time what it started (its chain too) and puts the playhead
    /// back on its cue; a second one while that fade runs (or a panic time of 0) stops it at once.
    Oops,
    PlayheadNext,
    PlayheadPrev,
    /// The playhead to the first cue of the next scene; past the last scene's first cue, to the last cue.
    SceneNext,
    /// The playhead to the first cue of its scene, or of the scene before if it is there already.
    ScenePrev,
    /// The playhead to the first cue of the list that runs, is paused or waits to start; nothing if none does.
    PlayheadToRunning,
    /// The playhead to a cue of the list; for one inside a group to the group around it in the list.
    SetPlayhead(CueId),
    /// Moves the playhead to a cue of the list and GOes, as one GO: refused as a whole by the GO lockout.
    GoCue(CueId),
    /// [`Control::LoadAt`] of a cue at a time in milliseconds after its GO (whole milliseconds, so an action stays
    /// `Eq`): what a soundboard button that loads a start point does.
    LoadAt(CueId, u64),
    /// The same, playing at once ([`Control::StartAt`]).
    StartAt(CueId, u64),
    /// Starts one cue (honouring its pre-wait) without moving the playhead,
    /// e.g. by its hotkey.
    StartCue(CueId),
    /// Stops one cue (the selected one).
    StopCue(CueId),
    /// Fades one cue out as FADE ALL does, over its time and along its curve, and stops it.
    FadeCue(CueId),
    /// Breaks off the fade-out to a stop of one cue (a group: of its cues),
    /// whatever started it: it comes back to the level it had and plays on,
    /// a playlist also with its next items. What its chain would have
    /// started stays broken off.
    KeepCue(CueId),
    /// Rehearsal jumps in a running cue (a group: in those inside it) by the jump times from the settings.
    JumpBack(CueId),
    JumpForward(CueId),
    /// To the "jump to end" lead time before the end.
    JumpEnd(CueId),
    /// A playlist goes on to its next item: the item playing fades out
    /// with its fade-out time (at once without one), then the gap runs as
    /// after an item that ended by itself; in the gap, the next item starts
    /// at once. Paused, the next item starts at once (no fade, no gap) and
    /// stays paused at its start. Not on the last item (without repeat).
    NextItem(CueId),
    /// Plays a sound or live cue on the preview output (or stops it if it is the
    /// one playing there); never touches the show.
    Preview(CueId),
    StopPreview,
    /// Holds a running cue (a group: everything in it), its pre-wait and
    /// playlist gap included, until it is resumed.
    PauseCue(CueId),
    ResumeCue(CueId),
    /// Pauses the cue if anything of it still plays, else resumes it.
    TogglePauseCue(CueId),
    PauseAll,
    ResumeAll,
    /// Pauses everything if anything still plays, else resumes everything.
    TogglePauseAll,
    /// Stops one cue and starts it again from the top.
    RestartCue(CueId),
    /// Leaves the innermost loop or vamp of one cue at its end.
    ExitLoopCue(CueId),
    /// What started a cue with [`Action::StartCue`] (a hotkey, MIDI control, soundboard button) was let go: fires its
    /// second trigger if it had [`jq_show::Cue::release_trigger`] at that start, whatever was changed meanwhile.
    ReleaseCue(CueId),
    /// Breaks off what one running cue (a group: anything in it) would
    /// still start by its follow setting: cues a time after its start or end, at its
    /// end, before that or at a loop exit. The cue itself plays on.
    CancelFollow(CueId),
    /// Moves one cue's level, pan or rate by the step from the settings.
    VolumeUp(CueId),
    VolumeDown(CueId),
    PanLeft(CueId),
    PanRight(CueId),
    RateUp(CueId),
    RateDown(CueId),
}

impl From<BoardAction> for Action {
    fn from(action: BoardAction) -> Self {
        match action {
            BoardAction::Go => Self::Go,
            BoardAction::FadeAll => Self::FadeAll,
            BoardAction::TogglePauseAll => Self::TogglePauseAll,
            BoardAction::StopAll => Self::StopAll,
            BoardAction::Panic => Self::Panic,
            BoardAction::Oops => Self::Oops,
            BoardAction::ResetShow => Self::ResetShow,
            BoardAction::PlayheadNext => Self::PlayheadNext,
            BoardAction::PlayheadPrev => Self::PlayheadPrev,
            BoardAction::SceneNext => Self::SceneNext,
            BoardAction::ScenePrev => Self::ScenePrev,
            BoardAction::PlayheadToRunning => Self::PlayheadToRunning,
            BoardAction::FadeBoard => Self::FadeBoard,
            BoardAction::StopBoard => Self::StopBoard,
            BoardAction::PageNext => Self::PageNext,
            BoardAction::PagePrev => Self::PagePrev,
            BoardAction::OpenPage(page) => Self::OpenPage(page),
            BoardAction::LoadAt { cue, secs, start } => {
                let ms = (secs.max(0.0) * 1000.0).round() as u64;
                if start { Self::StartAt(cue, ms) } else { Self::LoadAt(cue, ms) }
            }
        }
    }
}

/// What remote control does with values (OSC), the way control cues do;
/// not a cue in the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    /// FADE ALL over `time` seconds instead of the FADE ALL time.
    FadeAll {
        time: f64,
    },
    /// Loads cue `cue` of the list as if its GO had been `secs` ago, its follow cues and what it starts included:
    /// what would play now is there, paused, and the playhead on it; a GO on it plays on. Replaces the load before.
    /// Only for a cue that does not run; `None`: the cue at the playhead.
    LoadAt {
        cue: Option<CueId>,
        secs: f64,
    },
    /// The same, playing at once, as a GO on it would (the playhead moves on).
    StartAt {
        cue: Option<CueId>,
        secs: f64,
    },
    /// Fades one cue out over `time` seconds instead of FADE ALL's time, and stops it.
    FadeCue {
        cue: CueId,
        time: f64,
    },
    /// To `db`, or by `db` from the current level if `relative` (not below
    /// the show's minimum, where silence counts from), over `fade` seconds.
    Volume {
        cue: CueId,
        db: f64,
        fade: f64,
        relative: bool,
    },
    /// To `pan`, or by `pan` from the current pan if `relative`.
    Pan {
        cue: CueId,
        pan: f64,
        fade: f64,
        relative: bool,
    },
    Position {
        cue: CueId,
        to: PositionTo,
    },
    Reset {
        cue: CueId,
        fade: f64,
    },
    /// Rate to `rate` percent (or by `rate` points from the current rate if
    /// `relative`) and transposition to `transpose` semitones (or by them), each
    /// `None` unchanged, over `fade` seconds.
    Rate {
        cue: CueId,
        rate: Option<f64>,
        transpose: Option<f64>,
        relative: bool,
        fade: f64,
    },
    /// Starts, stops or resets a stopwatch of the show, by its id.
    Stopwatch {
        watch: String,
        action: StopwatchAction,
    },
    /// Moves a bus's fader (by the bus's id), live only: to `db`, or by `db` from where it stands or is going if
    /// `relative`, within the limits of busses ([`jq_show::LevelLimits::of_busses`]); at once (smoothed) or over `fade`
    /// seconds. Values that are no level (NaN, +∞) change nothing.
    BusLevel {
        bus: String,
        db: f64,
        fade: f64,
        relative: bool,
    },
    /// Mutes a bus (by its id) or opens it again, live only; `None` toggles. Its fader stays, or goes on moving.
    BusMute {
        bus: String,
        muted: Option<bool>,
    },
    /// Switches an effect of a bus (by its id) off or on, live only, over the saved switch; `None` toggles.
    BusEffectOff {
        bus: String,
        effect: EffectId,
        off: Option<bool>,
    },
    /// Switches an effect of what runs of a cue, or of what rings on, or moves one of its values, over `fade` seconds;
    /// over what is saved, as an effect cue does. What has no such effect is passed over.
    CueEffect {
        cue: CueId,
        effect: EffectRef,
        to: EffectTo,
        fade: f64,
    },
    /// The same with an effect of a bus (by its id).
    BusEffect {
        bus: String,
        effect: EffectRef,
        to: EffectTo,
        fade: f64,
    },
    /// A bus (by its id), or all, back to the saved level and effects, and unmuted.
    BusReset {
        bus: Option<String>,
    },
}

impl Control {
    /// Whether it is refused in show mode: there the effects of busses can be switched, but keep their values.
    pub fn is_for_editing(&self) -> bool {
        matches!(self, Self::BusEffect { to: EffectTo::Value { .. }, .. })
    }
}

/// What a [`Control`] makes of an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectTo {
    /// On or off; `None` toggles (of several effects: off if all are on, else on).
    On(Option<bool>),
    /// A value, or if `relative` that many from where it is or goes, within its range.
    Value { value: EffectValue, to: f64, relative: bool },
}

/// What a press on a soundboard button does. What it is for may be gone: then the runner says so.
pub fn press_of(button: &BoardButton) -> Action {
    match &button.content {
        ButtonContent::Cue(cue) => Action::StartCue(cue.id),
        ButtonContent::Link(link) => Action::StartCue(link.cue),
        ButtonContent::Action(button) => button.action.into(),
    }
}
