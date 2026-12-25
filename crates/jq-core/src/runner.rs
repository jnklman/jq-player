//! Show controller: cue list, playhead and the cue logic on top of the engine.
//! Keyboard, MIDI, OSC and buttons all end up as an [`Action`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Controller, Curve, END_BLEND, Event, Held, LoopExit, LoopPass, LoopRegion, PARAM_SMOOTHING,
    Sends, Shape, VoiceId, VoiceOut, VoiceParams, db_to_gain, gain_to_db,
};
use jq_i18n::Detail;
use jq_show::{
    BoardAction, BoardButton, BusSend, ButtonContent, Cue, CueId, CueKind, ExitLoop, ExitMode, FadeCurve,
    FadeDomain, FadeShape, FollowWhen, GoToCue, GroupMode, LiveCue, LoopLevel, OthersAction, OthersEffect,
    PageId, PauseAction, PositionTo, RATE_MAX, RATE_MIN, Repeat, SILENCE_DB, SecondTrigger, Show, SoundCue,
    Speed, StartFade, StartStopAction, Stopwatch, StopwatchAction, TRANSPOSE_MAX, Targets, Vamp,
    VolumeAction, VolumeCue, sends_to,
};
use serde::Serialize;

use crate::busses::{LiveSend, Slots, send_gain};
use crate::ducks::{Duck, Ducked, Ducks, Lowering, Reach, Way as DuckWay};
use crate::faders::{self, BusLog, Done, Faders, Step};
use crate::forward::{VirtualEngine, Voices};
use crate::inputs::{self, InputEngine, InputProblem, InputRoute, InputStatus, Inputs};
use crate::loader::{BufferCache, Hold, MediaLoader};
use crate::meters::{LevelMeter, MeterOf, Meters};
use crate::midi::{self, MidiSink};
use crate::notice::{CueName, FadingIgnores, LoadRefusal, Notice};
use crate::order::{Order, step_file};
use crate::osc::{self, OscOut};
use crate::parts;
use crate::preload::{self, Length, PreloadState, Standby};
use crate::settings::{InputPatches, LocalSettings, OutputMatrix};
use crate::watch::Stamps;

/// Sound cues after the playhead that are kept decoded.
const ARM_AHEAD: usize = 3;
const LOOP_CROSSFADE: Duration = Duration::from_millis(5);
/// Longest a streamed cue waits for the part it starts with before it plays
/// (silence where that part is missing).
const START_WAIT: Duration = Duration::from_secs(2);
/// Crossfade of an exit "immediate" from the current position to the exit.
const EXIT_CROSSFADE: Duration = Duration::from_millis(50);
/// Crossfade of rehearsal jumps within a running cue.
const JUMP_CROSSFADE: Duration = Duration::from_millis(20);
/// How fast a cue comes back to its level when its fade-out is broken off.
const KEEP_FADE: Duration = Duration::from_millis(500);
/// How long the engine has to tell where it ended the move of a send before it is asked again (its answer is lost if
/// nobody took its reports for long).
const FREEZE_ANSWER: Duration = Duration::from_secs(1);
/// A position cue to the previous mark within this many seconds after a
/// mark goes to the one before it.
const PREVIOUS_MARK_GRACE: f64 = 0.5;
/// Longest a reported position is carried on without a newer one (a stalled
/// device reports none), and how far it may be from the clock for the clock
/// to count (see [`Runner::position`]).
const POSITION_SLACK: f64 = 0.1;
/// A position this far (seconds) behind the expected one is a jump, not one
/// read late (see [`reported_at`]).
const READ_LATE: f64 = 0.04;
/// Longest time a show value is taken as (about 115 days): anything longer
/// is a typo, and must neither panic nor overflow `Instant`.
pub(crate) const MAX_SECS: f64 = 1e7;
/// Go-to cues that start their target, one inside the other, before a
/// chain counts as an endless loop and is broken off.
const GOTO_DEPTH: u32 = 16;
/// How long a soundboard page stays open before its buttons are loaded ahead
/// of others, so leafing through the pages loads nothing.
const PAGE_SETTLES: Duration = Duration::from_millis(300);
/// A waiting time that ran out less than this long ago counts as noticed
/// late: what follows counts from when it was due, so the delays of a long
/// chain do not add up. After a longer stall it counts from now.
const CATCH_UP: Duration = Duration::from_millis(100);
/// Timers of one tick counted from when they were due at most; after them
/// from now, so a loop of tiny waits ends the tick.
const CATCH_UP_TIMERS: usize = 64;
/// Longest the busses wait for the voices a show reset stops before they go back to their saved levels: a muted one
/// opened earlier would let the end of a cue through.
const RESET_WAIT: Duration = Duration::from_millis(100);
/// Commands the engine's queue keeps room for when the ducks of many voices change at once, so that the cues started
/// meanwhile play; the rest of the voices is told by the next tick.
const ROOM_KEPT: usize = 512;
/// GOs whose first cue is remembered for [`FollowState::root`].
const ROOTS_KEPT: usize = 64;

/// The longest time a cue can be loaded at (a day).
const MAX_LOAD_AT: f64 = 86_400.0;
/// Steps of a fast-forward at most (a timer, a fade's end or a voice's report each): more and its cues start each
/// other without end.
const MAX_FORWARD_STEPS: usize = 1_000_000;

/// What runs, set aside while a fast-forward plays (see [`Runner::load_at`]), or what the fast-forward left running.
struct Aside {
    active: Vec<Active>,
    timers: Vec<Timer>,
    fading: Vec<Fading>,
    group_follows: Vec<GroupFollow>,
    ducks: Vec<Duck>,
    /// In a fast-forward they only tell which cue moved a bus last; what it did is in [`Runner::bus_log`].
    faders: Faders,
    orders: HashMap<CueId, Order>,
    notices: Vec<Notice>,
    playhead: Option<usize>,
    last_list_go: Option<(u64, CueId)>,
    repeat_done: u32,
    endless: Option<(u64, Instant)>,
}

impl Aside {
    fn take(r: &mut Runner) -> Self {
        Self {
            active: std::mem::take(&mut r.active),
            timers: std::mem::take(&mut r.timers),
            fading: std::mem::take(&mut r.fading),
            group_follows: std::mem::take(&mut r.group_follows),
            ducks: r.ducks.set_aside(),
            faders: std::mem::take(&mut r.faders),
            orders: std::mem::take(&mut r.orders),
            notices: std::mem::take(&mut r.notices),
            playhead: r.playhead,
            last_list_go: r.last_list_go,
            repeat_done: r.repeat_done,
            endless: r.endless.take(),
        }
    }

    /// Back as it was.
    fn put_back(self, r: &mut Runner) {
        (r.active, r.timers, r.fading, r.group_follows, r.orders, r.notices) =
            (self.active, self.timers, self.fading, self.group_follows, self.orders, self.notices);
        r.ducks.put_back(self.ducks);
        r.faders = self.faders;
        (r.playhead, r.last_list_go, r.repeat_done, r.endless) =
            (self.playhead, self.last_list_go, self.repeat_done, self.endless);
    }

    /// All its times later by `by` (see [`RepeatSkip`]).
    fn shift(&mut self, by: Duration) {
        for a in &mut self.active {
            for at in [&mut a.started, &mut a.frame_at, &mut a.paused_at] {
                *at = at.map(|at| at + by);
            }
            if let Some(left) = &mut a.fade_left {
                left.since = left.since.map(|at| at + by);
            }
            for way in &mut a.send_ways {
                match &mut way.way {
                    Way::Moves(left) => left.since = left.since.map(|at| at + by),
                    Way::Ends(asked) => *asked += by,
                }
            }
        }
        for t in &mut self.timers {
            t.at += by;
        }
        for f in &mut self.fading {
            f.started += by;
            f.paused_at = f.paused_at.map(|at| at + by);
        }
        for f in &mut self.group_follows {
            f.last += by;
        }
        self.ducks.iter_mut().for_each(|duck| duck.shift(by));
    }

    /// Added to what runs (the ducks were before, see [`Runner::hand_over`]); the playhead where the fast-forward left
    /// it (a go-to cue may have moved it).
    fn join(self, r: &mut Runner) {
        r.active.extend(self.active);
        r.timers.extend(self.timers);
        r.fading.extend(self.fading);
        r.group_follows.extend(self.group_follows);
        r.orders.extend(self.orders);
        r.playhead = self.playhead;
        r.repeat_done = 0;
    }
}

/// A repeating playlist, the only thing a fast-forward plays, starting its first item again.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RepeatMark {
    cue: CueId,
    /// See [`Item::step`].
    step: usize,
    /// Items in the list.
    count: usize,
    /// When the item started.
    at: Instant,
    /// Voices and timers that run then.
    active: usize,
    timers: usize,
}

/// Whole passes of a repeating playlist a fast-forward jumps over: once its last two passes took equally long with
/// nothing else running, the passes that fit before the time it runs to are left out, and what it leaves running is
/// that much later (see [`Runner::load_at`]). A pass with nothing else running takes as long every time, in whatever
/// order it plays; one shuffled anew for each pass plays the pass it was jumped at again where it lands (see
/// [`crate::order::Order::jump`]).
#[derive(Default)]
struct RepeatSkip {
    /// The last starts of the first item, newest last.
    marks: Vec<RepeatMark>,
    /// The time jumped over, from the start it was jumped at, and the passes.
    skipped: Option<(Duration, RepeatMark, usize)>,
}

impl RepeatSkip {
    /// Takes the start `mark`; returns how long to jump over if the passes that fit before `until` can be.
    fn mark(&mut self, mark: RepeatMark, until: Instant) -> Option<Duration> {
        if self.skipped.is_some() || self.marks.last().is_some_and(|m| m.step == mark.step) {
            return None;
        }
        self.marks.push(mark);
        if self.marks.len() > 3 {
            self.marks.remove(0);
        }
        let [a, b, c] = self.marks[..] else { return None };
        let same = |x: RepeatMark, y: RepeatMark| {
            x.cue == y.cue && y.step == x.step + x.count && (x.active, x.timers) == (y.active, y.timers)
        };
        let pass = c.at.saturating_duration_since(b.at);
        let even = pass.abs_diff(b.at.saturating_duration_since(a.at)) <= Duration::from_micros(2);
        if !same(a, b) || !same(b, c) || !even || pass.is_zero() {
            return None;
        }
        let passes = (until.saturating_duration_since(c.at).as_nanos() / pass.as_nanos()) as u32;
        if passes == 0 {
            return None;
        }
        let by = pass * passes;
        self.skipped = Some((by, c, passes as usize));
        Some(by)
    }
}

/// The rest of a move that a voice handed over paused by a load is sent once it is resumed (see
/// [`Runner::hand_over`]): target and output frames (rate also pitch), and the curve.
#[derive(Clone, Copy, Debug)]
enum PendingMove {
    Pan(f32, u32, Curve),
    Speed(f32, f32, u32, Curve),
}

impl PendingMove {
    fn send(self, voice: VoiceId, engine: &mut Controller) {
        let _ = match self {
            Self::Pan(to, frames, curve) => engine.pan_to(voice, to, frames_to(frames, engine), curve),
            Self::Speed(rate, pitch, frames, curve) => {
                engine.speed_to(voice, rate, pitch, frames_to(frames, engine), curve)
            }
        };
    }
}

/// Files as a fast-forward needs them: their length only.
struct Lengths(HashMap<PathBuf, f64>);

impl MediaLoader for Lengths {
    fn load(&self, path: &std::path::Path, rate: u32, _: Hold) -> Result<AudioBuffer, Detail> {
        let secs = self.0.get(path).copied().ok_or(Detail::MediaCorrupt)?;
        let frames = (secs.clamp(0.0, MAX_SECS) * f64::from(rate)).round() as usize;
        Ok(AudioBuffer::streamed(rate, Arc::new(jq_engine::stream::StreamData::new(frames))))
    }
}

/// The time `frames` of the engine stand for.
fn frames_to(frames: u32, engine: &Controller) -> Duration {
    Duration::from_secs_f64(f64::from(frames) / f64::from(engine.config().sample_rate.max(1)))
}

/// Control commands shared by keyboard, MIDI and (later) OSC.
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
    /// still start by its follow setting: post-waits, auto-follows, cues at its
    /// end or before it, loop exits. The cue itself plays on.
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
    /// The stopwatch by its name (ignoring case) or id.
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
    /// A bus (by its id), or all, back to the saved level and unmuted.
    BusReset {
        bus: Option<String>,
    },
}

/// Snapshot for the UI, sent up to 20 times a second. Bars move on between two by their `progress_per_sec`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct State {
    pub playhead: Option<CueId>,
    pub active: Vec<ActiveState>,
    /// Cues waiting for their pre-wait to elapse.
    pub waiting: Vec<WaitingState>,
    /// Fade cues whose fade, and wait cues whose wait, is still in progress.
    pub fading: Vec<FadingState>,
    /// Playlist cues in the gap between two items (nothing of them plays).
    pub gaps: Vec<GapState>,
    /// The cue playing on the preview output.
    pub preview: Option<PreviewState>,
    /// GOs dropped by the GO lockout so far; the UI flashes GO when it
    /// changes.
    pub go_rejected: u32,
    /// Something is paused (PAUSE ALL then offers to resume).
    pub any_paused: bool,
    /// GOs taken on the playhead cue so far, if it repeats.
    pub repeat: Option<RepeatState>,
    /// Cues waiting to start by a chain, the next one of each.
    pub following: Vec<FollowState>,
    /// The show's stopwatches, in its order.
    pub stopwatches: Vec<StopwatchState>,
    /// The soundboard's open page.
    pub page: Option<PageId>,
    /// The show's busses, in its order. Their meters come apart from the state ([`Runner::take_meters`]).
    pub busses: Vec<BusState>,
}

/// A bus as it is mixed now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BusState {
    pub id: String,
    /// Where its fader is, dB, also during a fade; [`SILENCE_DB`] for silence. Whatever the mute.
    pub level_db: f64,
    pub muted: bool,
    /// That is not the saved level, or a fade is under way.
    pub differs: bool,
}

/// In whole seconds, as shown: the state only changes (and goes out to the
/// windows and remote clients) once a second while a stopwatch runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StopwatchState {
    pub id: String,
    /// Whole seconds it has run since it was last reset (rounded down).
    pub elapsed: i64,
    /// A countdown's time left in whole seconds, rounded up (0 for the
    /// second it runs out): its start time minus the time it has run;
    /// negative once it ran out (overtime). `None` for a stopwatch that
    /// counts up.
    pub remaining: Option<i64>,
    pub running: bool,
}

/// A stopwatch's time: what it ran before plus the run since `since`.
#[derive(Clone, Copy, Debug, Default)]
struct Watch {
    since: Option<Instant>,
    total: Duration,
}

impl Watch {
    fn elapsed(&self, now: Instant) -> Duration {
        self.total + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }
}

// Every bus of a show has a place in the engine.
const _: () = assert!(jq_show::MAX_BUSSES == jq_engine::MAX_BUSSES);

/// What a control cue's targets resolve to.
enum Hit {
    /// The cues as chosen (`targets`), and with everything inside them (`ids`).
    Cues {
        targets: Vec<CueId>,
        ids: Vec<CueId>,
    },
    All,
    /// Whatever goes to this bus.
    Bus(String),
}

impl Hit {
    /// True for a voice of cue `cue` that goes to `busses`.
    fn hits(&self, cue: CueId, busses: &[BusSend]) -> bool {
        match self {
            Hit::Cues { ids, .. } => ids.contains(&cue),
            Hit::All => true,
            Hit::Bus(bus) => sends_to(busses, bus),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RepeatState {
    pub done: u32,
    /// `None` = until the playhead is moved on.
    pub count: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FollowState {
    /// Starts once `after` reaches its point.
    pub cue: CueId,
    pub after: CueId,
    /// First cue of the chain (the one its GO started).
    pub root: CueId,
    /// `after` is paused, and the time left stands.
    pub paused: bool,
    /// Seconds; `None` while unknown (an open vamp, a loop exit).
    pub remaining: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PreviewState {
    pub cue: CueId,
    /// `false` while the file is still being loaded.
    pub playing: bool,
    pub elapsed: f64,
    /// 0…1 within start–end (from the position played from to the cue's
    /// end for [`Runner::preview_at`]).
    pub progress: f32,
    /// What `progress` grows by per second; 0 while the file loads.
    pub progress_per_sec: f32,
    /// Seconds in cue time (the file's time without parts; the draft's
    /// for [`Runner::preview_draft`]).
    pub position: f64,
}

struct Preview {
    cue: CueId,
    /// Plays this version of the cue instead of the show's ([`Runner::preview_draft`]).
    draft: Option<Box<SoundCue>>,
    /// Empty for a live cue.
    path: PathBuf,
    /// The input (its id) of a live cue.
    input: Option<String>,
    /// The frames of the file it reads first (see [`Runner::sound_places`]), held loaded and waited for.
    places: Vec<usize>,
    /// Set once the buffer is loaded and the voice started.
    voice: Option<VoiceId>,
    /// The voice fades in ([`PreviewSound::fades_in`]).
    fades_in: bool,
    /// Plays from here to `until` or the file's end ([`Runner::preview_at`])
    /// instead of the cue's start–end.
    from: Option<usize>,
    until: Option<usize>,
    /// The vamp whose loop point it plays ([`Runner::preview_vamp`]).
    loop_point: Option<LoopPoint>,
    /// Seconds after it started that it stops by itself (a loop point played).
    stops_after: Option<f64>,
    start_frame: usize,
    end_frame: usize,
    frame: usize,
    /// When `frame` was right (see [`reported_at`]), and the rate then.
    frame_at: Option<Instant>,
    rate: f32,
    started: Option<Instant>,
}

/// A vamp a preview loops in, in cue frames, and how long it plays on each
/// side of the jump back, in seconds of cue time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LoopPoint {
    start: usize,
    end: usize,
    lead: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActiveState {
    pub cue: CueId,
    pub elapsed: f64,
    /// Until the fade-out under way or the cue's own end is over, whichever
    /// comes first; `None` for endless loops.
    pub remaining: Option<f64>,
    /// Position within the start–end range, 0…1; stands at 1 for a live cue without a duration.
    pub progress: f32,
    /// What `progress` grows by per second as it plays now; 0 while it stands.
    pub progress_per_sec: f32,
    /// Level as it plays now, dB; −∞ for silence (`null` in JSON).
    pub level_db: f32,
    /// Balance as it plays now (−1 … +1), also while a pan cue moves it.
    pub pan: f32,
    /// Rate as it plays now, percent (100 = original), also while a rate
    /// cue moves it.
    pub rate: f32,
    /// Transposition as it plays now, semitones.
    pub transpose: f32,
    pub looping: bool,
    /// Position in a playlist cue.
    pub item: Option<ItemState>,
    /// A playlist item another one follows, not fading out to it yet
    /// (unless paused): [`Action::NextItem`] goes on.
    pub has_next: bool,
    /// Pass through the loop or vamp playback is in.
    pub pass: Option<PassState>,
    /// In the silence between two passes of a loop with a gap.
    pub loop_gap: Option<LoopGapState>,
    pub paused: bool,
    /// Waits for its file's start to be read; plays once it is (at most
    /// `START_WAIT` later).
    pub loading: bool,
    /// A fade-out to a stop is under way (not the cue's own at its end).
    pub fading_out: Option<FadeOut>,
    /// It is a live cue: its `elapsed` time is all it has of a position, and `remaining` and `progress` only count if
    /// it has a duration.
    pub live: Option<LiveState>,
}

/// What a running live cue plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LiveState {
    /// Nothing is heard of its input: it is missing, not assigned, has failed, is silent, or nothing comes from it. Not
    /// while it is being opened.
    pub dry: bool,
}

/// What ends with a fade-out to a stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeOut {
    /// The cue: a volume cue, its fade action, FADE ALL, panic, an exclusive
    /// cue.
    Stop,
    /// The playlist's item; the next one follows.
    NextItem,
}

impl Default for ActiveState {
    /// Silent, at the original rate.
    fn default() -> Self {
        Self {
            cue: CueId::default(),
            elapsed: 0.0,
            remaining: None,
            progress: 0.0,
            progress_per_sec: 0.0,
            level_db: f32::NEG_INFINITY,
            pan: 0.0,
            rate: 100.0,
            transpose: 0.0,
            looping: false,
            item: None,
            has_next: false,
            pass: None,
            loop_gap: None,
            paused: false,
            loading: false,
            fading_out: None,
            live: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct PassState {
    /// From 1.
    pub pass: u32,
    /// Passes in all; `None` = until left or stopped.
    pub count: Option<u32>,
    /// The vamp (from 1) for a cue with vamps; `None` for its loop.
    pub vamp: Option<usize>,
}

/// The silence after a pass of a loop, before the next pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LoopGapState {
    /// Seconds (real time, at the rate of now) until the next pass starts.
    pub remaining: f64,
    /// How much of the silence is over, 0…1.
    pub progress: f32,
    /// What `progress` grows by per second; 0 while paused.
    pub progress_per_sec: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ItemState {
    /// Position in the playing order (shuffled or not), 0-based.
    pub index: usize,
    /// The item's place in the list, 0-based (shuffled: not `index`).
    pub file: usize,
    pub count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WaitingState {
    pub cue: CueId,
    pub remaining: f64,
    pub paused: bool,
    /// First cue of its chain (the cue itself when its GO started it).
    pub root: CueId,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct GapState {
    pub cue: CueId,
    /// Seconds until the next item starts.
    pub remaining: f64,
    /// The item that starts then.
    pub next: ItemState,
    pub paused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct FadingState {
    pub cue: CueId,
    pub elapsed: f64,
    pub remaining: f64,
    /// 0…1.
    pub progress: f32,
    /// What `progress` grows by per second; 0 while paused.
    pub progress_per_sec: f32,
    pub paused: bool,
}

struct Fading {
    cue: CueId,
    started: Instant,
    duration: Duration,
    paused_at: Option<Instant>,
    /// What a volume, pan, rate or reset cue moves; a pause holds those
    /// moves, a stop ends them where they are.
    moves: Vec<Move>,
    /// What a cue that fades a bus moves (it has no `moves`).
    bus: Option<BusMove>,
    /// The GO it belongs to.
    go: u64,
}

impl Fading {
    /// It still has something to move. A cue that waits has nothing, and runs its time.
    fn goes_on(&self, faders: &Faders, moved: impl Fn(&Move) -> bool) -> bool {
        match &self.bus {
            Some(bus) => !bus.is_over(faders),
            None => self.moves.is_empty() || self.moves.iter().any(|m| !m.over && moved(m)),
        }
    }
}

/// The fader of a bus moved by a running cue.
#[derive(Clone, Debug)]
struct BusMove {
    bus: String,
    /// The number of the move (see [`Faders`]), or that of the fast-forward while `loaded`; `None`: it is over.
    id: Option<u64>,
    /// Of a load that does not play yet: it moves nothing so far (see [`HeldEffects`]).
    loaded: bool,
}

impl BusMove {
    /// Something newer moved the fader, or the bus is gone.
    fn is_over(&self, faders: &Faders) -> bool {
        self.id.is_none_or(|id| !self.loaded && faders.get(&self.bus).last.id != id)
    }

    /// The bus, if it moves its fader now.
    fn moving(&self, faders: &Faders) -> Option<&str> {
        (!self.loaded && !self.is_over(faders)).then_some(&self.bus)
    }
}

/// A voice's level, balance, speed or one of its sends moved by a running cue.
#[derive(Clone, Copy)]
struct Move {
    voice: VoiceId,
    ramp: Held,
    /// Something newer moves it now (see [`Runner::take_over`]).
    over: bool,
}

/// The cue that starts at another one's end, or some time after it.
#[derive(Clone, Copy, Debug)]
struct Next {
    cue: CueId,
    wait: Duration,
}

/// The cue after a group "at its end" (or later).
#[derive(Clone, Copy)]
struct GroupFollow {
    group: CueId,
    next: Next,
    go: u64,
    /// When the last thing in the group started or ended (as due, see
    /// [`CATCH_UP`]): the group's end once nothing in it runs.
    last: Instant,
}

struct Active {
    cue: CueId,
    voice: VoiceId,
    /// Where it is heard ([`Show::heard_sends`]), as the cue says now, or said last if it is deleted.
    busses: Vec<BusSend>,
    /// Sends a volume cue set, in place of those in `busses`; the next playlist item starts there. A send in a fade is
    /// where that goes.
    live_sends: Vec<LiveSend>,
    /// Both together as the engine was told: of a send in a fade, where that goes.
    sends: Sends,
    /// The sends that move by themselves, or did.
    send_ways: Vec<SendWay>,
    fade_out: f64,
    start_frame: usize,
    end_frame: usize,
    loop_mode: Repeat,
    loops: Vec<LoopRegion>,
    /// Loops that repeat until left (vamps, or an endless loop). A
    /// counted loop is not one: it can be left early only while it has
    /// passes left (see [`Active::counted_left`]).
    open_loops: usize,
    /// Loops this voice was told to leave so far.
    exits: usize,
    /// The counted loop over the range was left early: it ends after the
    /// pass it is on, which is now its last.
    cut_short: bool,
    started: Option<Instant>,
    /// The file's part at the start is still being read (see
    /// [`VoiceParams::wait_frames`]); cleared once it plays.
    loading: bool,
    frame: usize,
    gain: f32,
    looping: bool,
    /// The loop played through and the pass, as the engine last reported.
    pass: Option<LoopPass>,
    /// In the silence after a pass: file frames until the next one.
    gap: Option<usize>,
    /// The loops are the cue's vamps (else one loop over the range).
    vamps: bool,
    /// Cue to fire when this one ends by itself.
    follow: Option<Next>,
    /// Cue to fire at the engine's `NearEnd`, and the lead in seconds.
    near_end: Option<(CueId, f64)>,
    /// Cues to fire when the voice leaves a loop an exit-loop cue released.
    on_exit: Vec<OnExit>,
    /// What this voice plays, of a live cue.
    live: Option<LiveVoice>,
    /// Playlist item this voice plays.
    item: Option<Item>,
    /// Start the next playlist item when this one ends by itself.
    continues: bool,
    /// It did until a stop or fade-out ended the playlist: kept after all
    /// ([`Active::keep`]), it goes on.
    continued: bool,
    /// Volume a "fade to" set (as a cue volume, before normalization and
    /// limits); the next playlist item starts there.
    level: Option<f64>,
    /// Pan a pan cue set; the next playlist item starts there.
    pan_set: Option<f64>,
    /// `pan_set` came from relative steps only (keys, OSC `…/relative`): the next playlist item starts that far from
    /// its own pan instead of at it.
    pan_offset: bool,
    /// Balance as the engine last reported it.
    pan_now: f32,
    /// Rate and transposition a rate cue set (each `None` = the cue's own);
    /// the next playlist item starts there.
    speed_set: SpeedSet,
    /// The rate of `speed_set` came from relative steps only: the next playlist item starts that far from its own
    /// rate instead of at it.
    rate_offset: bool,
    /// The cue's own speed settings as last applied (live edits compare
    /// against it, like `pan`).
    speed: Speed,
    /// Rate and pitch as the engine last reported them.
    rate_now: f32,
    pitch_now: f32,
    /// The rate changed while playing: times are counted from the position
    /// instead of the clock.
    speed_moved: bool,
    /// When `frame` was right (see [`reported_at`]).
    frame_at: Option<Instant>,
    /// Fading out to a stop (fade out, FADE ALL, panic, exclusive): a reset
    /// leaves it alone, or it would undo the stop.
    stopping: bool,
    /// The time left of that fade; `None` without one (or with the short
    /// blend of a hard stop).
    fade_left: Option<FadeLeft>,
    /// What was ended where it was and not moved since; the engine tells the
    /// values ([`Event::Frozen`]).
    frozen: Vec<Held>,
    /// Normalization offset of the file played (with the loudest part's
    /// level, see [`normalize_of`]).
    normalize_db: f64,
    /// The loudest part's level when the voice started: its arrangement
    /// keeps it until the cue starts again, also through live edits.
    part_db: f64,
    /// Level the voice was started with (see [`Runner::level_db`]); live
    /// edits become a trim relative to it.
    base_db: f64,
    trim_db: f64,
    pan: f64,
    /// The GO (or direct start) this voice goes back to; what one GO starts
    /// is never "others" to itself (see [`Runner::affect_others`]).
    go: u64,
    paused_at: Option<Instant>,
    /// Fading out as one of the others of an exclusive cue, which the next
    /// one leaves alone.
    excluded: bool,
    /// What the engine was told of how others duck it, and it them.
    ducked: Ducked,
}

/// Time left of a fade-out to a stop, or of the move of a send; it stands
/// while the cue or the fade is paused.
#[derive(Clone, Copy, Debug)]
struct FadeLeft {
    /// Left at `since`, or all along while the fade stands (`None`).
    left: Duration,
    since: Option<Instant>,
}

impl FadeLeft {
    fn at(&self, now: Instant) -> Duration {
        self.left.saturating_sub(self.since.map_or(Duration::ZERO, |at| now.saturating_duration_since(at)))
    }

    /// Lets the fade stand or go on.
    fn hold(&mut self, held: bool, now: Instant) {
        if held != self.since.is_none() {
            *self = Self { left: self.at(now), since: (!held).then_some(now) };
        }
    }
}

/// How the send of a voice to the bus in `slot` comes to its gain.
#[derive(Clone, Copy, Debug)]
struct SendWay {
    slot: usize,
    way: Way,
}

#[derive(Clone, Copy, Debug)]
enum Way {
    /// It moves for this long.
    Moves(FadeLeft),
    /// The engine was told (then) to end the move where it was; [`Event::Frozen`] tells where.
    Ends(Instant),
}

/// What the engine is told of one send of a voice.
#[derive(Clone, Copy, Debug)]
enum SendTold {
    /// Moves it to this gain, in the time its [`SendWay`] has left.
    Move(f32, Curve),
    Hold(bool),
    Freeze,
}

/// What the engine's queue had no room for, sent by the next [`Runner::tick`] that finds some.
struct LostSend {
    voice: VoiceId,
    slot: usize,
    told: SendTold,
}

/// What the voice of a live cue plays.
struct LiveVoice {
    /// The input's id. The cue may name another one by now, which it plays the next time.
    input: String,
    /// The input had no slot in the engine, so nothing will ever be heard: the show has no such input, or too many.
    lost: bool,
}

impl Active {
    /// The input (its id) that is to be heard with this voice.
    fn input(&self) -> Option<&str> {
        self.live.as_ref().filter(|live| !live.lost).map(|live| live.input.as_str())
    }

    /// It has a rate, a position and loops to change: what comes in live has none.
    fn plays_file(&self) -> bool {
        self.live.is_none()
    }

    /// It lasts until it is stopped: a live cue without a duration.
    fn is_endless(&self) -> bool {
        self.live.is_some() && self.end_frame >= AudioBuffer::ENDLESS
    }

    fn live_send(&self, bus: &str) -> Option<&LiveSend> {
        self.live_sends.iter().find(|live| live.own.bus == bus)
    }

    fn set_live_send(&mut self, live: LiveSend) {
        self.live_sends.retain(|other| other.own.bus != live.own.bus);
        self.live_sends.push(live);
    }

    /// The time the move of the send to `slot` has left; none if it stands.
    fn send_left(&self, slot: usize, now: Instant) -> Duration {
        let left = self.send_ways.iter().find_map(|way| match way.way {
            Way::Moves(left) if way.slot == slot => Some(left.at(now)),
            _ => None,
        });
        left.unwrap_or_default()
    }

    /// The engine has still to tell where it ended the move of the send to `slot`.
    fn send_ends(&self, slot: usize) -> bool {
        self.send_ways.iter().any(|way| way.slot == slot && matches!(way.way, Way::Ends(_)))
    }

    /// `None`: the send stands.
    fn set_send_way(&mut self, slot: usize, way: Option<Way>) {
        self.send_ways.retain(|way| way.slot != slot);
        self.send_ways.extend(way.map(|way| SendWay { slot, way }));
    }

    /// It is heard on the bus in `slot`, or may be: also on its way to silence there.
    fn uses_slot(&self, slot: usize, now: Instant) -> bool {
        self.sends.gain(slot) > 0.0 || self.send_ends(slot) || !self.send_left(slot, now).is_zero()
    }

    /// The voice fades out to a stop over `d` from `now` on. A paused one
    /// ends at once.
    fn fade_to_stop(&mut self, d: Duration, now: Instant) {
        self.stopping = true;
        self.fade_left =
            (!d.is_zero() && self.paused_at.is_none()).then_some(FadeLeft { left: d, since: Some(now) });
    }

    /// Told to end at once: only the short blend of that is still heard.
    fn is_cut_off(&self) -> bool {
        self.stopping && self.fade_left.is_none() && !self.continues
    }

    /// The fade-out to a stop is broken off: the voice plays on.
    fn keep(&mut self) {
        (self.stopping, self.fade_left, self.excluded) = (false, None, false);
        self.continues |= std::mem::take(&mut self.continued);
    }

    /// No next item follows any more.
    fn end_items(&mut self) {
        self.continued |= std::mem::take(&mut self.continues);
    }

    /// The pass through the loop over the range, from 1.
    fn range_pass(&self) -> u32 {
        self.pass.map_or(1, |p| p.pass)
    }

    /// The counted loop over the range (vamps leave none) still has passes
    /// to come after the one it is on, so an exit can end it early.
    fn counted_left(&self) -> bool {
        !self.vamps
            && !self.cut_short
            && !self.loops.is_empty()
            && matches!(self.loop_mode, Repeat::Times(n) if self.range_pass() < n)
    }

    /// Passes through the loop over the range still to come after this one.
    fn passes_left(&self) -> u32 {
        match self.loop_mode {
            Repeat::Times(n) if !self.vamps && !self.cut_short => n.max(1).saturating_sub(self.range_pass()),
            _ => 0,
        }
    }
}

/// A playlist item playing.
#[derive(Clone, Copy, Debug)]
struct Item {
    /// Counted from the playlist's start, through all its passes.
    step: usize,
    /// The file played (index into the list).
    file: usize,
    /// Files in the list.
    count: usize,
}

impl Item {
    fn state(&self) -> ItemState {
        ItemState { index: self.step % self.count.max(1), file: self.file, count: self.count }
    }
}

/// An exit-loop cue's next cue, waiting for its target to leave the loop.
#[derive(Clone, Copy, Debug)]
struct OnExit {
    exit: CueId,
    next: CueId,
    /// Waits for the last loop (an exit from all loops).
    all: bool,
    go: u64,
}

/// The engine's form of a show curve's shape; a drawn one is worked out for the audio thread here.
fn engine_shape(shape: &FadeShape) -> Shape {
    match shape {
        FadeShape::Linear => Shape::Linear,
        FadeShape::SCurve => Shape::S,
        FadeShape::EaseIn => Shape::EaseIn,
        FadeShape::EaseOut => Shape::EaseOut,
        FadeShape::SlowTop => Shape::SlowTop,
        FadeShape::Custom(_) => Shape::custom(|t| shape.at(t, true)),
    }
}

/// The engine curve of a show curve, with its floor at `min_db`.
pub(crate) fn curve_from(curve: &FadeCurve, min_db: f64) -> Curve {
    let (floor, shape) = (min_db as f32, engine_shape(&curve.shape));
    match curve.domain {
        FadeDomain::Amplitude => Curve::amplitude(shape),
        FadeDomain::Decibel => Curve::decibel(floor, shape),
        FadeDomain::Fader => Curve::fader(floor, shape),
    }
}

/// Where a start cue starts a sound cue instead of its start position, and
/// how it fades in there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StartFrom {
    /// Seconds in cue time.
    secs: f64,
    fade: StartFade,
    /// Its own time for [`StartFade::Here`], not the cue's.
    fade_in: Option<f64>,
}

impl StartFrom {
    /// Where start cue `c` starts its targets, if not at their start.
    fn of(c: &jq_show::StartStopCue) -> Option<Self> {
        c.from.map(|secs| Self { secs, fade: c.start_fade, fade_in: c.fade_in })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum TimerKind {
    /// Pre-wait elapsed: fire the cue (`direct`: see [`Runner::trigger`];
    /// `from`: see [`Runner::trigger_from`]).
    Fire { direct: bool, from: Option<StartFrom> },
    /// The owner reached its follow point: trigger the cue.
    Follow,
    /// The gap after a playlist item is over: start step `step` (see
    /// [`Item::step`]).
    Item { step: usize, carry: Carry },
}

/// What a playlist's next item takes over from the one before: what a cue (or a value sent) set, as that value; what
/// relative steps moved, as that far from the item's own value. Its level is always the playlist's, below which each
/// item keeps its own gain.
#[derive(Clone, Debug, Default, PartialEq)]
struct Carry {
    /// See [`Active::level`].
    level: Option<f64>,
    /// See [`Active::pan_set`].
    pan: Option<f64>,
    /// Pan steps away from the item's own pan (see [`Active::pan_offset`]).
    pan_by: Option<f64>,
    /// See [`Active::speed_set`]; without the rate where `rate_by` has it.
    speed: SpeedSet,
    /// Rate steps away from the item's own rate (see [`Active::rate_offset`]).
    rate_by: Option<f64>,
    /// See [`Active::live_sends`].
    sends: Vec<LiveSend>,
}

impl Active {
    /// What the next item of its playlist takes over.
    fn carry(&self) -> Carry {
        let (pan, pan_by) = match self.pan_set {
            Some(pan) if self.pan_offset => (None, Some(pan - self.pan)),
            pan => (pan, None),
        };
        let (rate, rate_by) = match self.speed_set.rate {
            Some(rate) if self.rate_offset => (None, Some(rate - self.speed.rate)),
            rate => (rate, None),
        };
        let speed = SpeedSet { rate, ..self.speed_set };
        let sends = self.live_sends.clone();
        Carry { level: self.level, pan, pan_by, speed, rate_by, sends }
    }
}

/// Rate (percent) and transposition (semitones) set by a rate cue; `None`
/// keeps the cue's own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SpeedSet {
    rate: Option<f64>,
    transpose: Option<f64>,
}

impl SpeedSet {
    /// `speed` with what was set instead of its own values.
    fn over(self, speed: Speed) -> Speed {
        Speed {
            rate: self.rate.unwrap_or(speed.rate),
            transpose: self.transpose.unwrap_or(speed.transpose),
            ..speed
        }
    }
}

#[derive(Clone, Debug)]
struct Timer {
    at: Instant,
    cue: CueId,
    kind: TimerKind,
    /// The cue the timer belongs to (for a follow: the cue followed), which
    /// a pause holds it with.
    owner: CueId,
    go: u64,
    /// Time left while paused.
    paused: Option<Duration>,
    /// The go-to/start nesting it was set in, if it was due at once: it
    /// fires in the same tick, so a loop of cues with no time between them
    /// runs over the timers instead of recursion and is broken off the same
    /// way (see [`GOTO_DEPTH`]).
    depth: u32,
}

impl Timer {
    fn new(at: Instant, cue: CueId, kind: TimerKind, owner: CueId, go: u64) -> Self {
        Self { at, cue, kind, owner, go, paused: None, depth: 0 }
    }
}

pub struct Runner {
    show: Show,
    media_dir: PathBuf,
    settings: LocalSettings,
    engine: Controller,
    /// The show's busses in the engine.
    slots: Slots,
    /// What was done to them live.
    faders: Faders,
    /// The show's live inputs in the engines.
    inputs: Inputs,
    /// The peaks of busses, inputs and the device's channels, until they are taken.
    meters: Meters,
    /// After a show reset the busses wait for the voices to end, until then at most (see [`RESET_WAIT`]).
    busses_wait: Option<Instant>,
    /// The time of the last call that gave one, for those that do not; never that of a fast-forward.
    now: Instant,
    /// A running voice's sends could not be sent (see [`Runner::apply_sends`]).
    sends_behind: bool,
    /// What the engine has still to be told of single sends, in this order.
    lost_sends: Vec<LostSend>,
    cache: BufferCache,
    /// Start frames of the armed files' coming cues, kept loaded in streams.
    starts: HashMap<PathBuf, Vec<usize>>,
    /// How much of the cues started directly is loaded, as last planned.
    preload: PreloadState,
    /// Index into the cue list; `None` = past the last cue.
    playhead: Option<usize>,
    /// The soundboard's page opened last (see [`Runner::page`]).
    page: Option<PageId>,
    /// When it was turned to, until its buttons are loaded ahead ([`PAGE_SETTLES`]).
    page_turned: Option<Instant>,
    /// The buttons' own cues started so far, the latest first.
    played: Vec<CueId>,
    active: Vec<Active>,
    timers: Vec<Timer>,
    fading: Vec<Fading>,
    notices: Vec<Notice>,
    preview: Option<Preview>,
    /// Engine of a separate preview device; `None` = the main engine.
    preview_engine: Option<Controller>,
    /// Heard in place of the settings' level of the preview output
    /// ([`Runner::hear_preview_level`]).
    preview_level: Option<f64>,
    osc_out: Option<Box<dyn OscOut>>,
    midi_out: Option<Box<dyn MidiSink>>,
    /// Groups with auto-follow, until nothing in the group runs.
    group_follows: Vec<GroupFollow>,
    ducks: Ducks,
    /// Last GO number handed out (see [`Active::go`]).
    last_go_id: u64,
    /// Files still being copied into the media folder; not loaded until done.
    importing: HashSet<PathBuf>,
    /// The last GO taken, for the GO lockout.
    last_go: Option<Instant>,
    go_rejected: u32,
    /// End of the fade of the last panic.
    panic_until: Option<Instant>,
    /// The last GO on the list and the cue it started, which [`Action::Oops`] takes back.
    last_list_go: Option<(u64, CueId)>,
    /// The GO an oops fades out, and when that fade ends.
    oops_until: Option<(u64, Instant)>,
    /// The cues the last oops faded out (with what is inside them): a GO that comes to one of them while it still
    /// fades starts it again from the top, as a GO on it does, also by its chain.
    oops_faded: Vec<CueId>,
    /// The cues whose last start by hand ([`Action::StartCue`]) ends with a release ([`Action::ReleaseCue`]).
    releases: HashSet<CueId>,
    /// GOs taken on the playhead cue (Repeat); any playhead move resets it.
    repeat_done: u32,
    /// The cue each recent GO started first, and whether it was a direct
    /// start (hotkey, OSC): such cues cannot all be armed, so loading one on
    /// the spot is no warning.
    roots: Vec<(u64, CueId, bool)>,
    /// Go-to and start cues starting their targets in the current call.
    goto_depth: u32,
    /// The GO last broken off as an endless loop, and when: it starts nothing
    /// more by go-to and start cues in that call. Start cues with several
    /// targets would else try every way through the loop.
    endless: Option<(u64, Instant)>,
    /// Cues being fired, nested (a group fires its cues); arming waits
    /// until the outermost one is done.
    firing: u32,
    /// Stopwatch times by id, for the session.
    stopwatches: HashMap<String, Watch>,
    /// Playing orders of the shuffled playlists running.
    orders: HashMap<CueId, Order>,
    /// Orders drawn for the next start of shuffled playlists to come, so
    /// that the file they begin with can be armed.
    drawn: HashMap<CueId, Order>,
    rng: fastrand::Rng,
    /// The engine of a fast-forward under way (see [`Runner::load_at`]): voices go there instead.
    forward: Option<Box<VirtualEngine>>,
    /// The GO of the load waiting for its GO, and the cue it loaded (see [`Control::LoadAt`]).
    loaded: Option<(u64, CueId)>,
    /// Seconds of the show's files by path, as the session knows them, for a fast-forward.
    lengths: HashMap<PathBuf, f64>,
    /// Moves of voices a load holds paused, for when they are resumed (see [`PendingMove`]).
    pending_moves: Vec<(VoiceId, PendingMove)>,
    /// The cues a fast-forward fired, and when (see [`Runner::load_at`]).
    fired: Vec<(CueId, Instant)>,
    /// What the cues on the way of a load did to stopwatches and busses, for when it plays (see [`HeldEffects`]).
    held_effects: Option<HeldEffects>,
    /// What a fast-forward under way did to the busses so far.
    bus_log: BusLog,
    /// Cues started in the current chain, to be checked at its end (see [`Runner::tell_unheard`]).
    maybe_unheard: Vec<CueId>,
    /// A fast-forward jumps over whole passes of a repeating playlist (see [`RepeatSkip`]); tests compare with it
    /// off.
    pub(crate) skip_repeats: bool,
}

/// What the cues a load passed on its way did to what is not theirs alone, stopwatches and busses. It is done once the
/// load plays on: to the stopwatches as long after that as it was before the time it was loaded at, to the busses as
/// if it had just come to where it is by that time.
struct HeldEffects {
    /// The load's GO.
    go: u64,
    /// When it was loaded.
    since: Instant,
    /// Each stopwatch, what was done to it, and when.
    watches: Vec<(String, StopwatchAction, Instant)>,
    busses: BusLog,
}

impl Runner {
    pub fn new(
        show: Show,
        media_dir: PathBuf,
        settings: LocalSettings,
        engine: Controller,
        loader: Arc<dyn MediaLoader>,
    ) -> Self {
        let rate = engine.config().sample_rate;
        let now = Instant::now();
        let mut runner = Self {
            playhead: show.playable_from(0),
            show,
            media_dir,
            settings,
            engine,
            slots: Slots::new(rate, now),
            faders: Faders::default(),
            inputs: Inputs::new(),
            meters: Meters::default(),
            busses_wait: None,
            now,
            sends_behind: false,
            lost_sends: Vec::new(),
            cache: BufferCache::new(loader, rate),
            starts: HashMap::new(),
            preload: PreloadState::default(),
            page: None,
            page_turned: None,
            played: Vec::new(),
            active: Vec::new(),
            timers: Vec::new(),
            fading: Vec::new(),
            notices: Vec::new(),
            preview: None,
            preview_engine: None,
            preview_level: None,
            osc_out: None,
            midi_out: None,
            group_follows: Vec::new(),
            ducks: Ducks::default(),
            last_go_id: 0,
            importing: HashSet::new(),
            last_go: None,
            go_rejected: 0,
            panic_until: None,
            last_list_go: None,
            oops_until: None,
            oops_faded: Vec::new(),
            releases: HashSet::new(),
            repeat_done: 0,
            roots: Vec::new(),
            goto_depth: 0,
            endless: None,
            firing: 0,
            stopwatches: HashMap::new(),
            orders: HashMap::new(),
            drawn: HashMap::new(),
            rng: fastrand::Rng::new(),
            forward: None,
            loaded: None,
            lengths: HashMap::new(),
            pending_moves: Vec::new(),
            fired: Vec::new(),
            held_effects: None,
            bus_log: BusLog::default(),
            maybe_unheard: Vec::new(),
            skip_repeats: true,
        };
        // Before any voice, so what the show has set holds from the first sample.
        runner.sync_busses();
        runner.inputs.follow_show(&runner.show);
        runner.sync_inputs();
        runner.arm();
        runner
    }

    pub fn show(&self) -> &Show {
        &self.show
    }

    /// Replaces the show after an edit; the playhead stays on its cue.
    pub fn set_show(&mut self, show: Show) {
        let current = self.playhead_cue();
        let ducked = self.ducking_cues();
        self.faders.follow_edit(&self.show, &show);
        self.show = show;
        let watches = &self.show.stopwatches;
        self.stopwatches.retain(|id, _| watches.iter().any(|w| &w.id == id));
        // A running group deleted or dissolved: what is left of it would count
        // as over at once, and the edit would start its next cue.
        let show = &self.show;
        self.group_follows.retain(|f| show.cue(f.group).is_some_and(|c| matches!(c.kind, CueKind::Group(_))));
        self.playhead = current
            .and_then(|id| self.show.index_of(id))
            .or(self.playhead)
            .and_then(|i| self.show.playable_from(i));
        if self.playhead_cue() != current {
            self.repeat_done = 0;
        }
        self.arm();
        self.sync_busses();
        self.inputs.follow_show(&self.show);
        self.sync_inputs();
        self.apply_live_edits();
        self.follow_duck_edits(&ducked);
    }

    /// Brings the engine's busses and matrix in line with the show and the settings; only what changed is sent (see
    /// [`Slots`]).
    fn sync_busses(&mut self) {
        // Told once; [`Runner::tick`] tries again.
        let known = self.slots.is_behind();
        let (active, now) = (&self.active, self.now);
        let in_use = |slot| active.iter().any(|a| a.uses_slot(slot, now));
        let (show, faders, settings) = (&self.show, &self.faders, &self.settings);
        let synced = self.slots.sync(show, faders, settings, &mut self.engine, self.now, in_use);
        self.faders.changed = false;
        self.end_gone_meters();
        if let Err(e) = synced
            && !known
        {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }

    /// Brings the engines' input slots in line with what the show, the running cues, the preview and the settings want
    /// (see [`Inputs`]).
    fn sync_inputs(&mut self) {
        let playing = self.active.iter().filter_map(Active::input);
        let previewed = self.preview.as_ref().and_then(|p| p.input.as_deref());
        let (engine, preview) = (&mut self.engine, self.preview_engine.as_mut());
        self.inputs.sync(&self.settings.input_routing, playing, previewed, engine, preview);
        self.end_gone_meters();
    }

    /// What the engines need of the show's inputs now, in no certain order: whoever has the devices compares the ids
    /// ([`InputRoute::id`]) with those it serves already. To be looked at after each [`Runner::tick`].
    pub fn input_routes(&self) -> impl Iterator<Item = &InputRoute> {
        self.inputs.routes()
    }

    /// Hands in the reader for a route ([`InputRoute::id`]): it is heard from now on, in place of one handed in before.
    /// False if it was not taken (the route is gone, or the engine's queue is full) and is freed: a route that is still
    /// listed needs a new one then.
    pub fn connect_input(&mut self, route: u64, reader: jq_engine::InputReader) -> bool {
        self.inputs.connect(route, reader, &mut self.engine, self.preview_engine.as_mut())
    }

    /// How the input `input` (its id) is doing. To be told again whenever it may have changed, also after its route
    /// did, as a new source starts as [`InputStatus::Opening`]; true if it was news, so [`Runner::input_problem`] may
    /// give something else.
    pub fn set_input_status(&mut self, input: &str, status: InputStatus) -> bool {
        self.inputs.set_status(input, status)
    }

    /// Whether the input `input` (its id) is a program that at the moment also plays directly on the output of the show,
    /// and so is heard twice. To be told again as [`Runner::set_input_status`]. A running cue tells of it once: it goes
    /// with each pause of the program, which is also why it is no [`Runner::input_problem`].
    pub fn set_input_doubled(&mut self, input: &str, doubled: bool) {
        self.inputs.set_doubled(input, doubled);
    }

    /// Why a cue with the input `input` (its id) would not be heard, as far as show, settings and devices tell; `None`:
    /// all is well, or it is still being opened. Not that a program plays nothing at the moment or is muted, which is
    /// normal until its cue starts; of a running cue that is told by [`LiveState::dry`] and the notices.
    pub fn input_problem(&self, input: &str) -> Option<InputProblem> {
        let settings = &self.settings.input_routing;
        let problem = self.inputs.problem(&self.show, input, settings)?;
        let is_quiet = matches!(problem, InputProblem::Silent | InputProblem::Muted);
        let waits = is_quiet && self.inputs.is_program(input, settings);
        (!waits).then_some(problem)
    }

    /// Lets the inputs be these in place of the settings', to try them (settings dialog): all of them are taken in and
    /// metered, whether or not a cue uses them, and running cues are heard with them. `None` = the settings' again.
    /// Never part of the settings.
    pub fn hear_inputs(&mut self, inputs: Option<InputPatches>) {
        if self.inputs.tried != inputs {
            self.inputs.tried = inputs;
            self.sync_inputs();
        }
    }

    /// Tells that the live cue `cue`, just started, plays an input that is not heard. Of several with the same input at
    /// once one is named.
    fn tell_dry(&mut self, id: CueId) {
        let Some(cue) = self.show.cue(id) else { return };
        let CueKind::Live(live) = &cue.kind else { return };
        let (settings, input) = (&self.settings.input_routing, live.input.clone());
        // First what the show says: it has no such input, or too many.
        let problem = (self.inputs.problem(&self.show, &input, settings))
            .or_else(|| self.inputs.heard_problem(&input, settings));
        let name = self.show.input_name(&input).to_owned();
        let cue = CueName::of(cue);
        self.inputs.started(&input, problem.clone(), self.now);
        let Some(why) = problem else { return };
        let told = self.notices.iter_mut().find_map(|notice| match notice {
            Notice::LiveSilent { input, others, .. } if *input == name => Some(others),
            _ => None,
        });
        match told {
            Some(others) => *others += 1,
            None => self.notices.push(Notice::LiveSilent { cue, others: 0, input: name, why }),
        }
    }

    /// The inputs once per tick: what the engines have given back, and what has changed for the running cues.
    fn tend_inputs(&mut self) {
        self.sync_inputs();
        let playing = self.active.iter().filter(|a| !a.stopping).filter_map(Active::input);
        let playing: Vec<&str> = playing.collect();
        for (input, problem) in self.inputs.news(&playing, &self.settings.input_routing, self.now) {
            let input = self.show.input_name(&input).to_owned();
            self.notices.push(match problem {
                Some(why) => Notice::InputLost { input, why },
                None => Notice::InputBack { input },
            });
        }
        // (A paused one is heard only directly.)
        let heard = self.active.iter().filter(|a| !a.stopping && a.paused_at.is_none());
        let heard: Vec<&str> = heard.filter_map(Active::input).collect();
        for input in self.inputs.newly_doubled(&heard) {
            let input = self.show.input_name(&input).to_owned();
            self.notices.push(Notice::InputDoubled { input });
        }
    }

    /// The meters of what is gone go to 0.
    fn end_gone_meters(&mut self) {
        let (slots, inputs, ducks) = (&self.slots, &self.inputs, &self.ducks);
        self.meters.retain(|of| match of {
            MeterOf::Bus(bus) => slots.has(bus),
            MeterOf::Input(input) => inputs.has(input),
            MeterOf::Channel(_) => true,
            MeterOf::Key(cue) => ducks.listens_to(*cue),
        });
    }

    /// Tells the engine of faders and mutes moved since the last tick, before something else is done: a cue started
    /// after them finds them set. (Those of a fast-forward are none of the engine's.)
    fn flush_busses(&mut self) {
        if self.faders.changed && self.forward.is_none() {
            self.sync_busses();
        }
    }

    /// [`Control::BusLevel`].
    fn move_bus(&mut self, id: &str, db: f64, fade: f64, relative: bool) {
        if db.is_nan() || db == f64::INFINITY || (relative && db.is_infinite()) {
            return;
        }
        self.step_bus(id, Step { db, relative }, fade, &FadeCurve::default());
    }

    /// Moves a bus's fader over `fade` seconds (at once, but smoothly, if that is no time). A step counts from where
    /// the fader is going. Returns the move's number; `None` if the show has no such bus.
    fn step_bus(&mut self, id: &str, step: Step, fade: f64, curve: &FadeCurve) -> Option<u64> {
        let saved = self.show.bus(id)?.level_db;
        let limits = self.show.level_limits.of_busses();
        let time = (fade.is_finite() && fade > 0.0)
            .then(|| (secs(fade).max(PARAM_SMOOTHING), curve_from(curve, limits.min_db)));
        let level = step.level(self.faders.get(id).level(saved, limits), limits);
        let number = self.faders.set_level(id, Some(level), time);
        self.note_bus(id, Done::Moved(number, step, time));
        Some(number)
    }

    /// In a fast-forward: what is done to a bus, for when it plays.
    fn note_bus(&mut self, bus: &str, done: Done) {
        if let Some(virtual_engine) = &self.forward {
            self.bus_log.note(bus, virtual_engine.clock(), done);
        }
    }

    /// A volume cue moves the fader of `bus`: returns how long it takes. A bus the show does not have (any more) takes
    /// no time, so the chain goes on.
    fn fade_bus(&mut self, id: CueId, bus: &str, f: &VolumeCue, now: Instant, go: u64) -> Duration {
        let relative = f.action == VolumeAction::FadeBy;
        let db = f.volume_db.unwrap_or(if relative { 0.0 } else { f64::NEG_INFINITY });
        let duration = f.duration.unwrap_or(0.0);
        let Some(number) = self.step_bus(bus, Step { db, relative }, duration, &f.curve) else {
            return Duration::ZERO;
        };
        let duration = secs(duration);
        self.fading_for(id, now, go, duration, Vec::new());
        if !duration.is_zero()
            && let Some(fading) = self.fading.last_mut()
        {
            fading.bus = Some(BusMove { bus: bus.to_owned(), id: Some(number), loaded: false });
        }
        // What the same GO starts next finds the bus on its way.
        self.flush_busses();
        duration
    }

    /// The cues that fade busses let the faders stand while they are paused.
    fn hold_busses(&mut self) {
        let mut noted = Vec::new();
        for f in &self.fading {
            let Some(bus) = f.bus.as_ref().and_then(|bus| bus.moving(&self.faders)) else { continue };
            let held = f.paused_at.is_some();
            if self.faders.get(bus).last.held != held {
                noted.push((bus.to_owned(), held));
            }
        }
        for (bus, held) in noted {
            self.faders.hold(&bus, held);
            self.note_bus(&bus, Done::Held(held));
        }
        self.flush_busses();
    }

    /// A cue that faded a bus was ended: the fader stays where it is.
    fn freeze_bus(&mut self, ended: &BusMove) {
        if ended.loaded {
            if let (Some(held), Some(id)) = (&mut self.held_effects, ended.id) {
                held.busses.end_move(&ended.bus, id);
            }
            return;
        }
        let Some(id) = ended.moving(&self.faders) else { return };
        if self.forward.is_some() {
            // (A new move, so the one that ended is over.)
            self.faders.freeze(id, None);
            self.note_bus(id, Done::Frozen);
            return;
        }
        // Without a fade under way it has arrived.
        let Some((gain, _)) = self.slots.fade(id, &self.faders.get(id).last, self.now) else { return };
        self.faders.freeze(id, self.live_level(id, gain));
        self.flush_busses();
    }

    /// The live level of a bus whose fader was found at `gain`: none if that is the saved one.
    fn live_level(&self, bus: &str, gain: f32) -> Option<f64> {
        let saved = self.show.bus(bus)?.level_db;
        let saved = self.show.level_limits.of_busses().level(saved, 0.0).unwrap_or(SILENCE_DB);
        Some(faders::level_of(gain)).filter(|level| (level - saved).abs() > 0.01)
    }

    /// Where the engine ended the way of the bus in `slot` ([`Runner::freeze_bus`]).
    fn bus_frozen(&mut self, slot: usize, gain: f32) {
        let Some((bus, id)) = self.slots.frozen_at(slot, gain, self.now) else { return };
        let Some(saved) = self.show.bus(&bus).map(|bus| bus.level_db) else { return };
        if self.faders.get(&bus).last.id == id {
            let level = self.live_level(&bus, gain);
            self.faders.frozen_at(&bus, id, level);
            let gain = self.faders.get(&bus).gain(saved, self.show.level_limits.of_busses());
            self.slots.settle(&bus, gain);
        }
    }

    /// Does to the busses what the cues on the way of the load `go` did to them, from where they stand now. The fades
    /// still under way among `fading`, which came from the load, move them from now on.
    fn play_bus_log(&mut self, log: &BusLog, go: u64, fading: &mut [Fading]) {
        let limits = self.show.level_limits.of_busses();
        for id in log.busses() {
            let last = self.show.bus(&id).map(|bus| bus.level_db).map(|saved| {
                let fader = self.faders.get(&id);
                let gain = self.slots.gain(&id, self.now).unwrap_or_else(|| fader.gain(saved, limits));
                let level = fader.level(saved, limits);
                let played = log.play(&id, gain, level, limits, |time| self.engine.frames(time));
                let rate = f64::from(self.engine.config().sample_rate.max(1));
                let left = Duration::from_secs_f64(f64::from(played.ramp.left()) / rate);
                // What plays on the bus already must not click; what the load starts is at its level at once.
                let sounds = self.slots.slot_of(&id).is_some_and(|slot| {
                    let mut playing = self.active.iter().filter(|a| a.go != go && a.paused_at.is_none());
                    playing.any(|a| a.uses_slot(slot, self.now))
                });
                let stands = fading.iter().any(|f| {
                    f.paused_at.is_some() && f.bus.as_ref().is_some_and(|b| b.loaded && b.bus == id)
                });
                let mut start = played.ramp;
                if sounds && !stands {
                    // Where the fade is once the fader has got to it.
                    start.skip(self.engine.frames(PARAM_SMOOTHING).into());
                }
                let time = (!start.is_done()).then_some((left, played.curve));
                let way = faders::Move {
                    time,
                    from: (time.is_some() || !sounds).then(|| start.value()),
                    smooth: sounds,
                    ..faders::Move::default()
                };
                (played.last, self.faders.set(&id, Some(played.level), way))
            });
            for bus in fading.iter_mut().filter_map(|f| f.bus.as_mut()).filter(|b| b.loaded && b.bus == id) {
                let number = last.and_then(|(of, number)| (of.is_some() && of == bus.id).then_some(number));
                (bus.id, bus.loaded) = (number, false);
            }
        }
    }

    /// The saved level of a bus was set, if only to what it was: it takes the place of a live one.
    pub fn follow_saved_level(&mut self, bus: &str) {
        self.faders.set_level(bus, None, None);
    }

    /// The show's busses as they are at `now`.
    fn bus_states(&self, now: Instant) -> Vec<BusState> {
        let limits = self.show.level_limits.of_busses();
        let state = |bus: &jq_show::Bus| {
            let fader = self.faders.get(&bus.id);
            let level = fader.level(bus.level_db, limits);
            let fade = self.slots.fade(&bus.id, &fader.last, now);
            BusState {
                id: bus.id.clone(),
                level_db: fade.map_or(level, |(gain, _)| f64::from(gain_to_db(gain)).max(SILENCE_DB)),
                muted: fader.muted,
                differs: fade.is_some() || level != limits.level(bus.level_db, 0.0).unwrap_or(SILENCE_DB),
            }
        };
        self.show.busses.iter().map(state).collect()
    }

    /// Whether [`Runner::take_meters`] has something new.
    pub fn has_meters(&self) -> bool {
        self.meters.is_due()
    }

    /// The peaks of the busses, channels and keys since the last call, the loudest of each. Of one that fell silent
    /// meanwhile the next call gives the 0.
    pub fn take_meters(&mut self) -> Vec<LevelMeter> {
        self.meters.take()
    }

    /// Whether a meter is up: more is to come from the engine, or to be taken.
    pub fn is_metering(&self) -> bool {
        self.meters.is_up()
    }

    /// The runner ends: the meters still up go to 0.
    pub fn end_meters(&mut self) -> Vec<LevelMeter> {
        self.meters.retain(|_| false);
        self.meters.take()
    }

    /// The time between two reports of the engine: more often no meter changes.
    pub fn report_interval(&self) -> Duration {
        Duration::from_secs(1) / self.engine.config().report_rate_hz.max(1)
    }

    /// Lets the running cues go to their busses as the show has it now, at most at its maximum level. One that is
    /// deleted goes on where it went. A send whose level in the cue changed, or that is gone from it, takes the place of
    /// what a volume cue made of it; the others stay as those have them. What there is no room for is sent by the next
    /// [`Runner::tick`].
    fn apply_sends(&mut self) {
        let mut changed = Vec::new();
        for a in &mut self.active {
            let Some(busses) = self.show.cue(a.cue).and_then(|cue| cue.kind.busses()) else { continue };
            let heard = self.show.heard_sends(busses);
            for old in a.busses.iter().filter(|old| !heard.contains(old)) {
                let Some(slot) = self.slots.last_slot_of(&old.bus) else { continue };
                let new = heard.iter().find(|new| new.bus == old.bus);
                let new = new.filter(|new| self.slots.slot_of(&new.bus).is_some());
                changed.push((a.voice, slot, new.map_or(0.0, |new| send_gain(new.level_db))));
            }
            a.live_sends.retain(|live| heard.contains(&live.own));
            a.busses = heard;
        }
        // Each by itself, as a fade may be on its way to just this gain.
        for (voice, slot, gain) in changed {
            self.move_send(voice, slot, gain, PARAM_SMOOTHING, Curve::LINEAR);
        }

        let mut failed = None;
        let mut waits = false;
        let max = db_to_gain(self.show.level_limits.max_db as f32);
        for a in &mut self.active {
            let sends = match self.show.cue(a.cue).and_then(|cue| cue.kind.busses()) {
                Some(_) => self.slots.sends(&self.show, &a.busses, &a.live_sends),
                None => a.sends.with_max(max),
            };
            if sends == a.sends {
                continue;
            }
            // Not before what is still to be sent, nor while it is unknown where a send was ended: it would be moved on.
            if !self.lost_sends.is_empty() || a.send_ways.iter().any(|way| matches!(way.way, Way::Ends(_))) {
                waits = true;
                continue;
            }
            match self.engine.set_sends(a.voice, sends) {
                Ok(()) => {
                    a.send_ways.retain(|way| sends.gain(way.slot) == a.sends.gain(way.slot));
                    a.sends = sends;
                }
                Err(e) => failed = Some(e),
            }
        }
        let known = std::mem::replace(&mut self.sends_behind, waits || failed.is_some());
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }

    /// Moves one send of a voice to `gain` over `d` (smoothed at least; a paused voice's at once), in place of whatever
    /// moves it now.
    fn move_send(&mut self, voice: VoiceId, slot: usize, gain: f32, d: Duration, curve: Curve) {
        self.take_over(voice, Held::Send(slot));
        let now = self.clock();
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return };
        a.sends = a.sends.with(slot, gain);
        let left = FadeLeft { left: d.max(PARAM_SMOOTHING), since: Some(now) };
        a.set_send_way(slot, a.paused_at.is_none().then_some(Way::Moves(left)));
        self.tell_send(voice, slot, SendTold::Move(gain, curve));
    }

    /// Ends the move of a voice's send where it is, which the engine tells ([`Runner::send_frozen`]).
    fn freeze_send(&mut self, voice: VoiceId, slot: usize) {
        let now = self.clock();
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return };
        a.set_send_way(slot, Some(Way::Ends(now)));
        self.tell_send(voice, slot, SendTold::Freeze);
    }

    /// The engine ended the move of a voice's send at `gain`: that is its live level, unless it is the cue's own.
    fn send_frozen(&mut self, voice: VoiceId, slot: usize, gain: f32) {
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return };
        // Moved again meanwhile: that move's value counts.
        if !a.send_ends(slot) {
            return;
        }
        a.set_send_way(slot, None);
        a.sends = a.sends.with(slot, gain);
        let own = a.busses.iter().find(|send| self.slots.slot_of(&send.bus) == Some(slot));
        let Some(own) = own.cloned() else { return };
        let level_db = faders::level_of(gain);
        a.live_sends.retain(|live| live.own.bus != own.bus);
        if (level_db - own.level_db.clamp(SILENCE_DB, BusSend::MAX_DB)).abs() > 0.01 {
            a.live_sends.push(LiveSend { own, level_db, gain });
        }
    }

    /// The engine has told where all ended moves of sends stand.
    #[cfg(test)]
    pub(crate) fn sends_known(&self) -> bool {
        self.active.iter().flat_map(|a| &a.send_ways).all(|way| matches!(way.way, Way::Moves(_)))
    }

    /// Tells the engine something of one send, after what it has still to be told.
    fn tell_send(&mut self, voice: VoiceId, slot: usize, told: SendTold) {
        let send = LostSend { voice, slot, told };
        if self.lost_sends.is_empty() || self.forward.is_some() {
            let Err(e) = self.try_send(&send) else { return };
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
        // Only the last move counts, or that it was ended, and after it whether it is held.
        self.lost_sends.retain(|lost| {
            let same = (lost.voice, lost.slot) == (voice, slot);
            let stays =
                matches!((told, lost.told), (SendTold::Hold(_), SendTold::Move(..) | SendTold::Freeze));
            !same || stays
        });
        self.lost_sends.push(send);
    }

    fn try_send(&mut self, send: &LostSend) -> Result<(), jq_engine::EngineError> {
        let (voice, slot) = (send.voice, send.slot);
        let now = self.clock();
        let voices: &mut dyn Voices = match self.forward.as_deref_mut() {
            Some(virtual_engine) => virtual_engine,
            None => &mut self.engine,
        };
        // (The engine knows no voice that has ended.)
        let Some(a) = self.active.iter().find(|a| a.voice == voice) else { return Ok(()) };
        match send.told {
            SendTold::Move(gain, curve) => {
                voices.send_to(voice, slot, gain, a.send_left(slot, now).max(PARAM_SMOOTHING), curve)
            }
            SendTold::Hold(held) => voices.hold_send(voice, slot, held),
            SendTold::Freeze => voices.freeze(voice, Held::Send(slot)),
        }
    }

    /// Tells the engine of single sends what it had no room for, and asks again where it does not answer.
    fn tend_sends(&mut self) {
        while !self.lost_sends.is_empty() {
            let send = self.lost_sends.remove(0);
            if self.try_send(&send).is_err() {
                self.lost_sends.insert(0, send);
                break;
            }
        }
        let mut unanswered = Vec::new();
        for a in &self.active {
            unanswered.extend(a.send_ways.iter().filter_map(|way| match way.way {
                Way::Ends(asked) if self.now.saturating_duration_since(asked) >= FREEZE_ANSWER => {
                    Some((a.voice, way.slot))
                }
                _ => None,
            }));
        }
        for (voice, slot) in unanswered {
            self.freeze_send(voice, slot);
        }
    }

    /// The time by which moves are counted: that of a fast-forward under way, or else of now.
    fn clock(&self) -> Instant {
        self.forward.as_deref().map_or(self.now, VirtualEngine::now)
    }

    /// What the busses still need although nothing was changed: what the engine had no room for, and the slots of
    /// removed busses that no voice uses any more.
    fn tend_busses(&mut self) {
        self.tend_sends();
        let active = &self.active;
        let waits = !active.is_empty() && self.busses_wait.is_some_and(|until| self.now < until);
        if !waits {
            self.busses_wait = None;
        }
        let in_use = |slot| active.iter().any(|a| a.uses_slot(slot, self.now));
        let due = self.slots.is_due(&self.engine, self.now, in_use) || (self.faders.changed && !waits);
        if due {
            self.sync_busses();
        }
        if due || self.sends_behind {
            self.apply_sends();
        }
    }

    /// Tells that `cue`, just started, reaches no channel of the device: its busses are routed to none that exists, or
    /// silent. Its own volume does not count, which may still be raised. Of several at once one is named. While a chain
    /// of cues is started this waits for its end: one of them may fade the bus in, or the cue's send to it. A send in a
    /// fade counts as heard: it is, or will be.
    fn tell_unheard(&mut self, id: CueId) {
        if self.firing > 0 {
            return self.maybe_unheard.push(id);
        }
        let channels = self.engine.config().channels;
        let Some(cue) = self.show.cue(id).map(CueName::of) else { return };
        let Some(a) = self.active.iter().rev().find(|a| a.cue == id) else { return };
        let fading = a.send_ways.iter().filter(|way| a.send_left(way.slot, self.now) > PARAM_SMOOTHING);
        let sends = fading.fold(a.sends, |sends, way| sends.with(way.slot, 1.0));
        if self.slots.reach(&sends, channels, self.now) {
            return;
        }
        let told = self.notices.iter_mut().find_map(|notice| match notice {
            Notice::NotHeard { others, .. } => Some(others),
            _ => None,
        });
        match told {
            Some(others) => *others += 1,
            None => self.notices.push(Notice::NotHeard { cue, others: 0 }),
        }
    }

    /// Takes the media watcher's snapshot: changed files are read again and
    /// armed anew. Returns the running cues (and the preview) whose file
    /// changed; they go on with what they read before (a streamed file is
    /// read on, so it may sound wrong once overwritten in place).
    pub fn media_changed(&mut self, stamps: Stamps) -> Vec<CueId> {
        let changed = self.cache.check(stamps);
        if changed.is_empty() {
            return Vec::new();
        }
        let (show, media_dir) = (&self.show, &self.media_dir);
        let path_of = |a: &Active| {
            let files = show.cue(a.cue)?.media_files();
            let index = a.item.map_or(0, |item| item.file);
            Some(jq_show::paths::resolve(media_dir, files.get(index)?))
        };
        let mut playing: Vec<CueId> = self
            .active
            .iter()
            .filter(|a| path_of(a).is_some_and(|p| changed.contains(&p)))
            .map(|a| a.cue)
            .collect();
        if let Some(p) = self.preview.as_ref().filter(|p| p.voice.is_some() && changed.contains(&p.path)) {
            playing.push(p.cue);
        }
        playing.dedup();
        self.arm();
        playing
    }

    /// Files that were read as something else than the media watcher's
    /// last snapshot says: it may have missed a change and should look again.
    /// They are read once its next snapshot comes.
    pub fn take_suspect_files(&mut self) -> Vec<PathBuf> {
        self.cache.take_suspects()
    }

    /// Lets running cues follow `cue` while it is still being edited (a
    /// slider being dragged), outside the editor's history; the edit's end
    /// comes in as [`Runner::set_show`]. Until then the next GO plays the
    /// cue as given here. Cues linked with it follow as well. Returns false
    /// if there is no such cue.
    pub fn live_edit(&mut self, mut cue: Cue) -> bool {
        let ducked = self.ducking_cues();
        let Some(c) = self.show.cue_mut(cue.id) else { return false };
        cue.link = c.link;
        let id = cue.id;
        *c = cue;
        self.show.spread_link(id);
        self.inputs.follow_show(&self.show);
        self.sync_inputs();
        self.apply_live_edits();
        self.follow_duck_edits(&ducked);
        true
    }

    /// Lets running sound, live and playlist cues follow edits to their volume,
    /// normalization, pan, speed and busses, so levels can be set while listening (ducking as well, see
    /// [`Runner::follow_duck_edits`]). Other fields apply on the next GO, also a live cue's input.
    fn apply_live_edits(&mut self) {
        let mut trims = Vec::new();
        let mut pans = Vec::new();
        let mut speeds = Vec::new();
        for a in &mut self.active {
            // Rate, pitch and transposition of sound and playlist cues; a
            // value changed on the cue replaces what a rate cue set.
            let own = match self.show.cue(a.cue).map(|c| &c.kind) {
                Some(CueKind::Sound(s)) => Some(s.speed),
                Some(CueKind::Playlist(p)) => {
                    p.items.get(item_file(a)).map(|item| item.overrides.speed_over(p.speed))
                }
                _ => None,
            };
            if let Some(own) = own
                && own != a.speed
            {
                if own.rate != a.speed.rate {
                    a.speed_set.rate = None;
                }
                if own.transpose != a.speed.transpose {
                    a.speed_set.transpose = None;
                }
                a.speed = own;
                a.speed_moved = true;
                let (rate, pitch) = a.speed_set.over(own).factors();
                speeds.push((a.voice, rate as f32, pitch as f32));
            }
            // Volume, normalization offset and pan of sound and playlist
            // cues (an item's: with its own gain and pan).
            let (volume_db, normalize_db, pan) = match self.show.cue(a.cue).map(|c| &c.kind) {
                Some(CueKind::Sound(s)) => (s.volume_db, s.normalize_db.unwrap_or(0.0) + a.part_db, s.pan),
                Some(CueKind::Live(l)) => (l.volume_db, a.normalize_db, l.pan),
                Some(CueKind::Playlist(p)) => {
                    let (offset_db, pan) = item_offset_pan(p, item_file(a));
                    (p.volume_db, offset_db + a.part_db, pan)
                }
                _ => continue,
            };
            a.normalize_db = normalize_db;
            let level = self.show.level_limits.level(volume_db, a.normalize_db);
            let trim_db = level.unwrap_or(SILENCE_DB) - a.base_db;
            if trim_db != a.trim_db {
                a.trim_db = trim_db;
                let gain = if level.is_none() { 0.0 } else { db_to_gain(trim_db as f32) };
                trims.push((a.voice, gain));
            }
            if pan != a.pan {
                // An edited pan takes over from a pan cue's, also for the next item.
                a.pan = pan;
                a.pan_set = None;
                pans.push((a.voice, pan.clamp(-1.0, 1.0) as f32));
            }
        }
        for (v, gain) in trims {
            self.send(|e| e.set_trim(v, gain));
        }
        for (v, pan) in pans {
            self.take_over(v, Held::Pan);
            self.send(|e| e.set_pan(v, pan));
        }
        for (v, rate, pitch) in speeds {
            self.take_over(v, Held::Speed);
            self.send(|e| e.set_speed(v, rate, pitch));
        }
        self.apply_sends();
    }

    /// After the show folder moved; files are armed again from there.
    pub fn set_media_dir(&mut self, media_dir: PathBuf) {
        self.media_dir = media_dir;
        self.arm();
    }

    /// Files being copied into the media folder; once a file leaves the
    /// set, it is armed like any other.
    pub fn set_importing(&mut self, files: HashSet<PathBuf>) {
        if files != self.importing {
            self.importing = files;
            self.arm();
        }
    }

    /// Hands what outlives the audio device to `next`, a runner on the
    /// reopened output for the same show: the stopwatch times (a countdown
    /// keeps running), the GO count of Repeat, the GO lockout and the last
    /// panic, the orders drawn for shuffled playlists to come and the files
    /// being imported. Only while idle: running cues are not handed over, but for those that fade a bus.
    /// The busses `next` has set up itself, from the show and the settings; if it is the same show they get their live
    /// levels and mutes, and a running fade goes on for the time it had left, with its cue (or stands, paused with
    /// it). Meters still up go to 0. The inputs have new routes ([`Runner::input_routes`]), as `next` has another engine;
    /// what is known of their devices goes on.
    pub fn carry_over(&mut self, next: &mut Runner) {
        self.meters.retain(|_| false);
        next.meters = std::mem::take(&mut self.meters);
        if next.show.id == self.show.id {
            // What is tried goes on (the settings dialog is still open).
            next.preview_level = self.preview_level;
            next.slots.tried = self.slots.tried.take();
            self.inputs.carry_over(&mut next.inputs);
            next.sync_inputs();
            self.faders.follow_edit(&self.show, &next.show);
            let (slots, now) = (&self.slots, self.now);
            next.faders = self.faders.carried(&next.show, |bus, last| slots.fade(bus, last, now));
            next.sync_busses();
            let (from, to) = (self.now, next.now);
            let there = |at: Instant| to.checked_sub(from.saturating_duration_since(at)).unwrap_or(to);
            // (Their moves keep their numbers.) What a load holds is not handed over.
            for mut f in std::mem::take(&mut self.fading) {
                let goes_on = f.bus.as_ref().is_some_and(|bus| bus.moving(&next.faders).is_some());
                if goes_on && next.show.cue(f.cue).is_some() {
                    (f.started, f.paused_at) = (there(f.started), f.paused_at.map(there));
                    next.fading.push(f);
                }
            }
        }
        next.last_go_id = next.last_go_id.max(self.last_go_id);
        next.roots = std::mem::take(&mut self.roots);
        next.stopwatches = std::mem::take(&mut self.stopwatches);
        next.stopwatches.retain(|id, _| next.show.stopwatches.iter().any(|w| &w.id == id));
        next.repeat_done = if next.playhead == self.playhead { self.repeat_done } else { 0 };
        (next.last_go, next.go_rejected, next.panic_until) =
            (self.last_go, self.go_rejected, self.panic_until);
        next.drawn = std::mem::take(&mut self.drawn);
        next.page = self.page;
        next.played = std::mem::take(&mut self.played);
        next.importing = std::mem::take(&mut self.importing);
        next.arm();
    }

    pub fn settings(&self) -> &LocalSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: LocalSettings) {
        let replan = settings.preload_memory_mb != self.settings.preload_memory_mb;
        let reroute = settings.output_routing != self.settings.output_routing
            || settings.output_levels != self.settings.output_levels;
        let repatch = settings.input_routing != self.settings.input_routing;
        let preview_moved = settings.preview_level_db != self.settings.preview_level_db;
        self.settings = settings;
        if preview_moved {
            self.trim_preview();
        }
        if reroute {
            self.sync_busses();
        }
        if repatch {
            self.sync_inputs();
        }
        if replan {
            self.arm();
        }
    }

    /// True if no cue is running or waiting for its pre-wait.
    pub fn is_idle(&self) -> bool {
        self.active.is_empty() && self.timers.is_empty()
    }

    /// Like [`Runner::is_idle`], and no preview plays either.
    pub fn is_quiet(&self) -> bool {
        self.is_idle() && self.preview.is_none()
    }

    /// Whether the UI's state changes by itself although the show is quiet:
    /// a stopwatch runs, files are being loaded (armed), or a cue with a
    /// duration (wait, or a fade with nothing playing to move) or a bus's
    /// fade runs.
    pub fn is_lively(&self) -> bool {
        self.slots.is_fading(self.now)
            || self.stopwatches.values().any(|w| w.since.is_some())
            || self.cache.is_loading()
            || self.fading.iter().any(|f| f.paused_at.is_none())
    }

    /// Lets previews, also one that plays, be heard at `db` in place of the
    /// settings' level of the preview output, to try it (settings dialog);
    /// `None` = at the settings' again. Never part of the settings.
    pub fn hear_preview_level(&mut self, db: Option<f64>) {
        if self.preview_level != db {
            self.preview_level = db;
            self.trim_preview();
        }
    }

    /// Lets this matrix be heard in place of the settings', also by what
    /// plays, to try it (settings dialog); `None` = the settings' again.
    /// Never part of the settings.
    pub fn hear_matrix(&mut self, matrix: Option<OutputMatrix>) {
        if self.slots.tried != matrix {
            self.slots.tried = matrix;
            self.sync_busses();
        }
    }

    /// The level previews are heard at, linear.
    fn preview_gain(&self) -> f32 {
        let db = self.preview_level.unwrap_or(self.settings.preview_level_db);
        if db <= SILENCE_DB { 0.0 } else { db_to_gain(db.min(crate::Route::MAX_DB) as f32) }
    }

    /// Uses a separate device's engine for previews (`None` = main engine);
    /// a running preview stops.
    pub fn set_preview_engine(&mut self, engine: Option<Controller>) {
        self.stop_preview();
        self.preview_engine = engine;
        self.inputs.new_preview_engine();
    }

    /// Where OSC cues send to; without one they report an error.
    pub fn set_osc_out(&mut self, out: Box<dyn OscOut>) {
        self.osc_out = Some(out);
    }

    /// Where MIDI cues send to; `None` = no output (they report an error).
    pub fn set_midi_out(&mut self, out: Option<Box<dyn MidiSink>>) {
        self.midi_out = out;
    }

    /// The item (its index in the playlist) that playlist `cue` plays now, unless it is on its way out.
    pub fn playing_item(&self, cue: CueId) -> Option<usize> {
        self.active.iter().find(|a| a.cue == cue && !a.stopping).and_then(|a| a.item).map(|item| item.file)
    }

    pub fn playhead_cue(&self) -> Option<CueId> {
        self.playhead.map(|i| self.show.cues[i].id)
    }

    /// The cues in no group (the list's, then the soundboard's own) that run, are paused or wait to start, themselves
    /// or something inside them.
    pub fn running_roots(&self) -> Vec<CueId> {
        let runs = |cue: &&Cue| {
            self.is_running(cue.id) || (matches!(cue.kind, CueKind::Group(_)) && self.is_running_tree(cue.id))
        };
        self.show.roots().filter(runs).map(|cue| cue.id).collect()
    }

    /// Whether the cue runs, is paused or waits to start, itself or (a group) something inside it.
    pub fn runs(&self, cue: CueId) -> bool {
        self.is_running_tree(cue)
    }

    /// Whether toggling the pause of `cues` together pauses them: if any of them still plays; else it resumes them all.
    pub fn toggling_pauses(&self, cues: &[CueId]) -> bool {
        let ids: Vec<CueId> = cues.iter().flat_map(|cue| self.with_descendants(*cue)).collect();
        self.is_playing(Some(&ids))
    }

    /// GOs dropped by the GO lockout so far ([`State::go_rejected`]).
    pub fn go_rejected(&self) -> u32 {
        self.go_rejected
    }

    /// True if the playhead cue's file is decoded and GO starts without disk access.
    /// A streamed file counts once the chunks at the start position are loaded (with parts, at every place of the
    /// file its first seconds read).
    pub fn is_armed(&self, id: CueId) -> bool {
        let ready = |file: &str, start: f64, sound: Option<&SoundCue>| {
            let path = jq_show::paths::resolve(&self.media_dir, file);
            let start = self.frame_at(start);
            self.cache.buffer(&path).is_some_and(|b| match sound {
                Some(s) => self.sound_places(s, &path, start).into_iter().all(|f| b.is_ready_at(f)),
                None => b.is_ready_at(start),
            })
        };
        match self.show.cue(id).map(|c| &c.kind) {
            Some(CueKind::Sound(s)) => s.is_placeholder() || ready(&s.file, s.start, Some(s)),
            Some(CueKind::Playlist(p)) => {
                // Shuffled: the file the order drawn for its next start begins with.
                let order = self.drawn.get(&id).filter(|order| order.fits(p));
                if !p.shuffle.is_off() && order.is_none() && !p.items.is_empty() {
                    return false;
                }
                step_file(order, 0, p.items.len())
                    .and_then(|file| p.item(file))
                    .is_none_or(|item| ready(&item.file, item.start, Some(&item)))
            }
            Some(CueKind::Group(g)) => g.cues.iter().all(|c| self.is_armed(c.id)),
            _ => true,
        }
    }

    fn frame_at(&self, secs: f64) -> usize {
        (secs.max(0.0) * self.engine.config().sample_rate as f64).round() as usize
    }

    /// The frames of file `path` that sound cue `s` reads first when it starts at cue frame `start` (see
    /// [`parts::file_places`]): `start` itself without parts.
    fn sound_places(&self, s: &SoundCue, path: &Path, start: usize) -> Vec<usize> {
        let frames = self.cache.buffer(path).map(|b| b.frames()).or_else(|| self.cache.frames(path));
        parts::file_places(s, start, frames, self.engine.config().sample_rate as f64)
    }

    /// Like [`Runner::sound_places`] for file `index` of cue `id` (a playlist's item; another kind of cue reads its
    /// file at `start`).
    fn cue_places(&self, id: CueId, index: usize, path: &Path, start: usize) -> Vec<usize> {
        match self.show.cue(id).map(|c| &c.kind) {
            Some(CueKind::Sound(s)) => self.sound_places(s, path, start),
            Some(CueKind::Playlist(p)) => match p.item(index % p.items.len().max(1)) {
                Some(item) => self.sound_places(&item, path, start),
                None => vec![start],
            },
            _ => vec![start],
        }
    }

    /// Streamed files keep loaded where the next cues start in them (and
    /// where position cues to come jump to); a file no longer wanted there
    /// (still playing, say) lets those parts go.
    fn hint_streams(&self) {
        let preview = self.preview.as_ref().map(|p| (p.path.as_path(), &p.places));
        for (path, buffer) in self.cache.buffers() {
            let Some(stream) = buffer.stream() else { continue };
            let mut hints = self.starts.get(path).cloned().unwrap_or_default();
            hints.extend(preview.filter(|(p, _)| *p == path).into_iter().flat_map(|(_, places)| places));
            if stream.hints() != hints {
                stream.set_hints(hints);
            }
        }
    }

    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    pub fn handle(&mut self, action: Action, now: Instant) {
        // (A cue of a fast-forward may have its second trigger do something.)
        if self.forward.is_none() {
            self.now = now;
        }
        self.flush_busses();
        match action {
            Action::Go => self.go(now),
            Action::StopAll => self.stop_all(),
            Action::FadeAll => self.fade_all(self.settings.fade_all, now),
            Action::Panic => {
                let fade = secs(self.settings.panic_fade);
                if fade.is_zero() || self.panic_until.is_some_and(|until| now < until) {
                    self.panic_until = None;
                    self.stop_all();
                } else {
                    self.cancel_all();
                    self.panic_until = Some(now + fade);
                    self.active.iter_mut().for_each(|a| a.fade_to_stop(fade, now));
                    let c = self.curve(&self.settings.panic_curve);
                    self.send(|e| e.fade_all(fade, c));
                }
            }
            Action::Oops => self.oops(now),
            Action::ResetShow => {
                self.stop_all();
                (self.panic_until, self.last_list_go, self.oops_until) = (None, None, None);
                self.oops_faded.clear();
                self.stopwatches.clear();
                self.faders.reset(None);
                self.busses_wait = Some(now + RESET_WAIT);
                self.page = None;
                self.set_playhead(0);
            }
            Action::PlayheadNext => self.set_playhead(self.playhead.map_or(self.show.cues.len(), |i| i + 1)),
            Action::PlayheadPrev => {
                let i = self.playhead.unwrap_or(self.show.cues.len());
                // Back past scene markers and disarmed cues; with none but them before, on the first cue.
                let prev = (0..i).rev().find(|&k| self.show.cues[k].is_playable()).unwrap_or(0);
                self.set_playhead(prev);
            }
            // The playhead at the end of the list (none) stays there going forward.
            Action::SceneNext if self.playhead.is_none() => {}
            Action::SceneNext | Action::ScenePrev => {
                let forward = action == Action::SceneNext;
                if let Some(i) =
                    jq_show::scene_start(&self.show.cues, self.playhead, forward, Cue::is_playable)
                {
                    self.set_playhead(i);
                }
            }
            Action::PlayheadToRunning => {
                if let Some(i) = self.show.cues.iter().position(|cue| self.is_running_tree(cue.id)) {
                    self.set_playhead(i);
                }
            }
            Action::SetPlayhead(id) => {
                if let Some(i) = self.show.index_of(self.show.root_of(id)) {
                    self.set_playhead(i);
                }
            }
            Action::GoCue(id) => {
                if let Some(i) = self.show.index_of(id).filter(|_| !self.go_locked_out(now)) {
                    if self.show.cues[i].disarmed {
                        // A GO on this cue, not on the one the playhead passes on to.
                        self.set_playhead(i);
                        self.notices.push(Notice::Disarmed { cue: CueName::of(&self.show.cues[i]) });
                    } else {
                        self.move_playhead(i);
                        self.go(now);
                    }
                }
            }
            Action::LoadAt(id, ms) => {
                self.control(Control::LoadAt { cue: Some(id), secs: ms as f64 / 1000.0 }, now);
            }
            Action::StartAt(id, ms) => {
                self.control(Control::StartAt { cue: Some(id), secs: ms as f64 / 1000.0 }, now);
            }
            Action::FadeCue(id) => self.fade_cue(id, Some(self.settings.fade_all), now),
            Action::FadeBoard => {
                let running = |cue: &&Cue| {
                    let tree = self.with_descendants(cue.id);
                    self.active.iter().any(|a| tree.contains(&a.cue) && !a.stopping)
                        || self.timers.iter().any(|t| tree.contains(&t.cue))
                };
                let ids: Vec<CueId> = self.show.board_cues().filter(running).map(|cue| cue.id).collect();
                for id in ids {
                    self.fade_cue(id, Some(self.settings.fade_all), now);
                }
            }
            Action::StopBoard => {
                let ids = self.show.board_cues().map(|cue| cue.id).collect();
                self.stop_hit(&self.cues_hit(ids), None);
            }
            Action::OpenPage(page) => match self.show.page(page) {
                Some(_) => self.turn_page(page, now),
                None => self.notices.push(Notice::PageGone),
            },
            Action::PageNext => self.step_page(1, now),
            Action::PagePrev => self.step_page(-1, now),
            Action::KeepCue(id) => self.keep(&self.with_descendants(id)),
            Action::JumpBack(id) => {
                self.jump(id, now, self.settings.jump_back, |a, step| a.frame.saturating_sub(step));
            }
            Action::JumpForward(id) => {
                self.jump(id, now, self.settings.jump_forward, |a, step| a.frame + step)
            }
            Action::JumpEnd(id) => {
                let lead = self.settings.jump_end;
                self.jump(id, now, lead, |a, step| a.end_frame.saturating_sub(step).max(a.start_frame));
            }
            Action::NextItem(id) => self.skip_item(id, now),
            Action::StartCue(id) => {
                let Some(cue) = self.show.cue(id) else { return self.notices.push(Notice::CueGone) };
                if cue.release_trigger {
                    self.releases.insert(id);
                } else {
                    self.releases.remove(&id);
                }
                if self.show.button_of(id).is_some() {
                    self.played.retain(|played| *played != id);
                    self.played.insert(0, id);
                }
                let go = self.new_go(id, true);
                self.trigger(id, now, true, go);
            }
            Action::Preview(id) => {
                // A preview from a position switches to the cue's own.
                let same = self.preview.as_ref().is_some_and(|p| p.cue == id && p.from.is_none());
                self.stop_preview();
                if !same {
                    self.start_preview(id, None, None, None, None);
                }
            }
            Action::StopPreview => self.stop_preview(),
            // Its post-wait ends with it: the operator broke off the chain.
            Action::StopCue(id) => self.stop_hit(&self.cue_hit(id), None),
            Action::PauseCue(id) => self.set_paused(Some(&self.with_descendants(id)), true, now),
            Action::ResumeCue(id) => self.set_paused(Some(&self.with_descendants(id)), false, now),
            Action::TogglePauseCue(id) => {
                let ids = self.with_descendants(id);
                self.set_paused(Some(&ids), self.is_playing(Some(&ids)), now);
            }
            Action::PauseAll => self.set_paused(None, true, now),
            Action::ResumeAll => self.set_paused(None, false, now),
            Action::TogglePauseAll => self.set_paused(None, self.is_playing(None), now),
            Action::RestartCue(id) => {
                self.remove_now(&self.with_descendants(id));
                let go = self.new_go(id, true);
                self.trigger(id, now, true, go);
            }
            Action::ExitLoopCue(id) => {
                self.exit_loops(&self.with_descendants(id), ExitLoop::default());
            }
            Action::ReleaseCue(id) => {
                if self.releases.contains(&id) && self.is_running_tree(id) {
                    let go = self.new_go(id, true);
                    self.second_trigger(id, now, go);
                }
            }
            Action::CancelFollow(id) => {
                let ids = self.with_descendants(id);
                self.timers.retain(|t| t.kind != TimerKind::Follow || !ids.contains(&t.owner));
                self.group_follows.retain(|f| !ids.contains(&f.group));
                for a in self.active.iter_mut().filter(|a| ids.contains(&a.cue)) {
                    // A playlist goes on with its items: they are not a chain.
                    (a.follow, a.near_end) = (None, None);
                    a.on_exit.clear();
                }
            }
            Action::VolumeUp(cue) | Action::VolumeDown(cue) => {
                let step = self.settings.volume_step_db.abs();
                let db = if matches!(action, Action::VolumeUp(_)) { step } else { -step };
                self.control(Control::Volume { cue, db, fade: 0.0, relative: true }, now);
            }
            Action::PanLeft(cue) | Action::PanRight(cue) => {
                let step = self.settings.pan_step.abs();
                let pan = if matches!(action, Action::PanRight(_)) { step } else { -step };
                self.control(Control::Pan { cue, pan, fade: 0.0, relative: true }, now);
            }
            Action::RateUp(cue) | Action::RateDown(cue) => {
                let step = self.settings.rate_step.abs();
                let rate = if matches!(action, Action::RateUp(_)) { step } else { -step };
                let rate = Some(rate);
                self.control(Control::Rate { cue, rate, transpose: None, relative: true, fade: 0.0 }, now);
            }
        }
    }

    /// The seconds of the show's files, by path, for a load at a time (see [`Control::LoadAt`]).
    pub fn set_file_lengths(&mut self, lengths: HashMap<PathBuf, f64>) {
        self.lengths = lengths;
    }

    /// Plays cue `id` of the list from its GO `secs` ago to now without sound, on a virtual engine (see
    /// [`crate::forward`]), with what runs set aside meanwhile; then starts what plays now where it is, paused for a
    /// load (`start` false) or playing. OSC and MIDI cues on the way send nothing.
    fn load_at(&mut self, id: CueId, secs_ago: f64, start: bool, now: Instant) {
        let Some(cue) = self.show.cue(id) else { return self.notices.push(Notice::CueGone) };
        let name = CueName::of(cue);
        let refuse = |r: &mut Self, why| r.notices.push(Notice::LoadRefused { cue: name.clone(), why });
        let Some(index) = self.show.index_of(id) else { return refuse(self, LoadRefusal::NotInList) };
        if cue.disarmed {
            return self.notices.push(Notice::Disarmed { cue: name });
        }
        // The load before ends first, unless it plays by now (resumed some other way): the cue may be one it holds.
        if let Some((go, _)) = self.loaded.take()
            && !self.go_plays(go)
        {
            self.remove_go(go);
            self.held_effects = None;
        }
        if self.is_running_tree(id) {
            return refuse(self, LoadRefusal::Running);
        }
        let ago = secs(secs_ago.clamp(0.0, MAX_LOAD_AT));
        let t0 = now.checked_sub(ago).unwrap_or(now);
        let ago = now.saturating_duration_since(t0);
        let rate = self.engine.config().sample_rate;
        let live = Aside::take(self);
        let lengths: Arc<dyn MediaLoader> = Arc::new(Lengths(self.lengths.clone()));
        let cache = std::mem::replace(&mut self.cache, BufferCache::new(lengths, rate));
        let virtual_engine = VirtualEngine::new(rate, t0);
        let mut end = virtual_engine.frames_in(ago);
        self.forward = Some(Box::new(virtual_engine));
        // The time it runs to: now, less the passes of a playlist jumped over.
        let mut until = now;
        let mut skip = RepeatSkip::default();
        let go = self.new_go(id, true);
        self.fired.clear();
        self.bus_log = BusLog::default();
        self.go_on(index, t0, go, true);
        let mut settled = false;
        for _ in 0..MAX_FORWARD_STEPS {
            let Some(virtual_engine) = self.forward.as_deref_mut() else { break };
            let clock = virtual_engine.clock();
            let due = self.next_due().map(|at| {
                let virtual_engine = self.forward.as_deref().expect("set above");
                virtual_engine.frames_in(at.saturating_duration_since(t0)).max(clock)
            });
            let Some(virtual_engine) = self.forward.as_deref_mut() else { break };
            let reached = virtual_engine.advance_until(due.unwrap_or(end).min(end));
            // A hair later than the frame: what is due at it is due then.
            let at = t0 + virtual_engine.duration_of(reached) + Duration::from_micros(1);
            self.tick(at.min(until));
            // (What the tick's commands made the voices report is taken by the next one.)
            let reported = self.forward.as_deref().is_some_and(VirtualEngine::has_events);
            if reached >= end && !reported && self.next_due().is_none_or(|at| at > until) {
                settled = true;
                break;
            }
            if !reported
                && self.skip_repeats
                && let Some(mark) = self.repeat_mark()
                && let Some(by) = skip.mark(mark, until)
            {
                until -= by;
                let virtual_engine = self.forward.as_deref().expect("set above");
                end = virtual_engine.frames_in(until.saturating_duration_since(t0));
            }
        }
        let virtual_engine = self.forward.take().expect("set above");
        let mut fired = std::mem::take(&mut self.fired);
        let mut busses = std::mem::take(&mut self.bus_log);
        busses.end = virtual_engine.clock();
        let mut played = Aside::take(self);
        for f in &mut played.fading {
            if let Some(bus) = &mut f.bus {
                bus.id = bus.id.filter(|id| played.faders.get(&bus.bus).last.id == *id);
                bus.loaded = true;
            }
        }
        if let Some((by, mark, passes)) = skip.skipped {
            played.shift(by);
            for (_, at) in fired.iter_mut().filter(|(_, at)| *at >= mark.at) {
                *at += by;
            }
            let steps = passes * mark.count;
            for item in played.active.iter_mut().filter(|a| a.cue == mark.cue).filter_map(|a| a.item.as_mut())
            {
                item.step += steps;
            }
            for t in played.timers.iter_mut().filter(|t| t.cue == mark.cue) {
                if let TimerKind::Item { step, .. } = &mut t.kind {
                    *step += steps;
                }
            }
            if let Some(order) = played.orders.get_mut(&mark.cue) {
                order.jump(mark.step, steps, &mut self.rng);
            }
        }
        self.cache = cache;
        live.put_back(self);
        if !settled {
            return refuse(self, LoadRefusal::Endless);
        }
        // A cue runs at most once at a time: what the time leaves running must not run already.
        let clash = (played.active.iter().map(|a| a.cue))
            .chain(played.fading.iter().map(|f| f.cue))
            .chain(played.timers.iter().filter(|t| t.kind != TimerKind::Follow).map(|t| t.cue))
            .chain(played.group_follows.iter().map(|f| f.group))
            .find(|cue| self.is_running_tree(*cue));
        if let Some(cue) = clash.and_then(|cue| self.show.cue(cue)) {
            let cue = CueName::of(cue);
            return self.notices.push(Notice::LoadRefused { cue, why: LoadRefusal::Running });
        }
        let watches = self.watches_of(&fired);
        if start {
            // What the cues on the way did to those that ran already, done now.
            self.replay_on_live(&fired, go, now);
            // Before the voices, which start with the busses as they are by now.
            self.play_bus_log(&busses, go, &mut played.fading);
            self.flush_busses();
        }
        self.hand_over(*virtual_engine, played, start);
        if start {
            // A cue on the way may have paused one that fades a bus.
            self.hold_busses();
            for (watch, action, at) in watches {
                self.stopwatch(&watch, action, at);
            }
            self.last_list_go = Some((go, id));
        } else {
            self.loaded = Some((go, id));
            self.held_effects = Some(HeldEffects { go, since: now, watches, busses });
            let held = self.cues_of_go(go);
            self.set_paused(Some(&held), true, now);
            self.set_playhead(index);
        }
        self.arm();
    }

    /// Starts the voices of a fast-forward on the engine where they are and takes on what the fast-forward left
    /// running (`played`), after what runs already.
    fn hand_over(&mut self, virtual_engine: VirtualEngine, mut played: Aside, start: bool) {
        let mut voices = HashMap::new();
        // Before the voices, which feed the ducks and obey them, those of what runs already too, from the first frame.
        for duck in std::mem::take(&mut played.ducks) {
            let way = self.ducks.join(duck, !start, self.now);
            self.sync_ducks(way);
        }
        for h in virtual_engine.hand_over() {
            let mut p = h.params;
            // A live input is itself; there is no file.
            if p.buffer.live_slot().is_none() {
                let Ok((file, _)) = self.cache.get_now(&h.file) else { continue };
                // The file in place of its stand-in, arranged the same way.
                p.buffer = parts::rearranged(&p.buffer, file);
            }
            p.paused |= !start;
            p.wait_frames = self.engine.frames(START_WAIT) as usize;
            let loading = !ready_at(&p.buffer, p.start);
            let (frame, paused) = (p.start, p.paused);
            let of = played.active.iter().find(|a| a.voice == h.id);
            let ducked =
                of.map_or(Ducked::default(), |a| self.ducks.wanted(a.cue, a.go, &a.busses, a.ducked));
            (p.duck, p.feeds, p.obeys) = (ducked.gain, ducked.feeds, ducked.obeys);
            let Ok(voice) = self.engine.play(p) else { continue };
            let engine = &mut self.engine;
            let _ = engine.set_envelope(voice, h.envelope, h.stop);
            let _ = engine.hold_fade(voice, h.envelope_held);
            let _ = engine.set_trim(voice, h.trim);
            let _ = engine.hold_pan(voice, h.pan_held);
            let _ = engine.hold_speed(voice, h.speed_held);
            // On their own ways, a paused voice's too: the engine knows where they go, as the runner does, so an edit
            // moves only the send it is about.
            for send in &h.sends {
                let _ = engine.set_send_ramp(voice, send.slot, send.gain);
                let _ = engine.hold_send(voice, send.slot, send.held);
            }
            for exit in &h.exits {
                let _ = engine.exit_loop(voice, *exit, false, h.stop_on_exit);
            }
            // The rest of its other moves; a paused voice would take them at once, so it gets them when it is resumed.
            let moves =
                (h.pan.map(|((pan, frames), curve)| PendingMove::Pan(pan, frames, curve))).into_iter().chain(
                    h.speed
                        .map(|(rate, pitch, frames, curve)| PendingMove::Speed(rate, pitch, frames, curve)),
                );
            if paused {
                self.pending_moves.extend(moves.map(|m| (voice, m)));
            } else {
                moves.for_each(|m| m.send(voice, &mut self.engine));
            }
            if let Some(a) = played.active.iter_mut().find(|a| a.voice == h.id) {
                (a.voice, a.frame, a.loading, a.pass, a.frame_at) = (voice, frame, loading, h.pass, None);
                a.ducked = ducked;
            }
            voices.insert(h.id, voice);
        }
        played.active.retain(|a| voices.values().any(|v| *v == a.voice));
        let started: Vec<CueId> = played.active.iter().map(|a| a.cue).collect();
        for f in &mut played.fading {
            for m in &mut f.moves {
                if let Some(v) = voices.get(&m.voice) {
                    m.voice = *v;
                }
            }
        }
        played.join(self);
        for id in started {
            self.tell_unheard(id);
            self.tell_dry(id);
        }
    }

    /// Sends the voices `voices`, just resumed, the rest of the moves a load handed them over with (see
    /// [`PendingMove`]), unless something newer moves them by now.
    fn send_pending_moves(&mut self, voices: &[VoiceId]) {
        if self.pending_moves.is_empty() {
            return;
        }
        let (due, kept) =
            std::mem::take(&mut self.pending_moves).into_iter().partition(|(v, _)| voices.contains(v));
        self.pending_moves = kept;
        for (voice, m) in due {
            let ramp = match m {
                PendingMove::Pan(..) => Held::Pan,
                PendingMove::Speed(..) => Held::Speed,
            };
            let moves = self.fading.iter().flat_map(|f| &f.moves);
            if moves.filter(|m| m.voice == voice && m.ramp == ramp).any(|m| !m.over) {
                m.send(voice, &mut self.engine);
            }
        }
    }

    /// What the stopwatch cues among `fired` do to the show's stopwatches, and when.
    fn watches_of(&self, fired: &[(CueId, Instant)]) -> Vec<(String, StopwatchAction, Instant)> {
        (fired.iter())
            .filter_map(|&(id, at)| match &self.show.cue(id)?.kind {
                CueKind::Stopwatch(w) => Some((w.stopwatch.clone()?, w.action, at)),
                _ => None,
            })
            .collect()
    }

    /// The stopwatch and bus cues a load passed act once it plays (whatever played it on: a GO, a resume), see
    /// [`HeldEffects`].
    fn release_held_effects(&mut self, now: Instant) {
        if !self.held_effects.as_ref().is_some_and(|held| self.go_plays(held.go)) {
            return;
        }
        let Some(held) = self.held_effects.take() else { return };
        let late = now.saturating_duration_since(held.since);
        for (watch, action, at) in held.watches {
            self.stopwatch(&watch, action, at + late);
        }
        let mut fading = std::mem::take(&mut self.fading);
        self.play_bus_log(&held.busses, held.go, &mut fading);
        self.fading = fading;
    }

    /// A start at a time: what the cues a fast-forward fired (`fired`, with when) do to the cues that ran already
    /// (fading out the others; volume, pan, rate and reset cues, stops, pauses, jumps and loop exits on them), done to
    /// these now as far as it would have come by now: a fade over by now is done at once, one part-way takes the rest
    /// of its time. As part of the GO `go`; the chains of the cues on the way are the fast-forward's, as are the ducks,
    /// of which [`Runner::hand_over`] brings those that last.
    fn replay_on_live(&mut self, fired: &[(CueId, Instant)], go: u64, now: Instant) {
        for &(id, at) in fired {
            let Some(cue) = self.show.cue(id).cloned() else { continue };
            let late = now.saturating_duration_since(at);
            let left = |d: f64| (d - late.as_secs_f64()).max(0.0);
            if let Some(mut effect) = self.effect_on_others(&cue) {
                effect.fade = left(effect.fade);
                if effect.effect == OthersAction::FadeOut {
                    self.fade_others(&cue, &effect, now, go);
                }
            }
            match &cue.kind {
                // See `play_bus_log`.
                CueKind::Volume(f) if f.fades_bus().is_some() => {}
                CueKind::Volume(f) => {
                    let hit = self.hit(id, &f.targets);
                    let (duration, voices) = self.apply_volume(&hit, f, Some(id), now, late);
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::Pan(p) => {
                    let hit = self.hit(id, &p.targets);
                    let d = left(p.duration);
                    let voices = self.apply_pan(&hit, p.pan, p.relative, secs(d), &p.curve);
                    let duration = self.moving(&voices, d);
                    self.fading_for(
                        id,
                        now,
                        go,
                        duration,
                        voices.into_iter().map(|v| (v, Held::Pan)).collect(),
                    );
                }
                CueKind::Rate(r) => {
                    let hit = self.hit(id, &r.targets);
                    let d = left(r.duration);
                    let set = SpeedSet { rate: r.rate, transpose: r.transpose };
                    let voices = self.apply_rate(&hit, set, r.relative, secs(d), &r.curve);
                    let duration = self.moving(&voices, d);
                    let voices = voices.into_iter().map(|v| (v, Held::Speed)).collect();
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::Reset(r) => {
                    let hit = self.hit(id, &r.targets);
                    let d = left(r.duration);
                    let voices = self.apply_reset(&hit, secs(d));
                    let moved: Vec<VoiceId> = voices.iter().map(|(v, _)| *v).collect();
                    let duration = self.moving(&moved, d);
                    self.fading_for(id, now, go, duration, voices);
                }
                CueKind::StartStop(c) if c.action == StartStopAction::Stop => {
                    let hit = self.hit(id, &c.targets);
                    self.stop_hit(&hit, Some(id));
                }
                CueKind::Pause(c) => {
                    let hit = self.hit(id, &c.targets);
                    self.pause_hit(&hit, c.action, now);
                }
                CueKind::Position(c) => {
                    let hit = self.hit(id, &c.targets);
                    // Where a jump to a time would be by now; one by a time is the same from where the cue is now.
                    let to = match c.to {
                        PositionTo::Absolute { secs } => {
                            PositionTo::Absolute { secs: secs + late.as_secs_f64() }
                        }
                        to => to,
                    };
                    let crossfade =
                        self.engine.frames(Duration::from_secs_f64(c.crossfade_ms.clamp(0.0, 1e4) / 1e3));
                    self.apply_position(&hit, to, crossfade, now);
                }
                CueKind::ExitLoop(d) => {
                    let hit = self.hit(id, &d.targets);
                    let ids = self.hit_cues(&hit);
                    self.exit_loops(&ids, d.exit);
                }
                _ => {}
            }
        }
    }

    /// The first item of a repeating playlist in the list's order starting again, with nothing else running in the
    /// fast-forward (see [`RepeatSkip`]).
    fn repeat_mark(&self) -> Option<RepeatMark> {
        // The newest: the item before may still fade out (of a list of one, it is the first item too).
        let first = (self.active.iter())
            .filter(|a| a.item.is_some_and(|i| i.step > 0 && i.step % i.count.max(1) == 0))
            .max_by_key(|a| a.item.map(|i| i.step))?;
        let (cue, item) = (first.cue, first.item?);
        let CueKind::Playlist(p) = &self.show.cue(cue)?.kind else { return None };
        let only = self.active.iter().all(|a| a.cue == cue && a.paused_at.is_none())
            && self.timers.iter().all(|t| t.cue == cue && t.owner == cue && t.paused.is_none())
            && self.fading.is_empty()
            && self.group_follows.is_empty()
            && self.ducks.iter().all(|d| d.by == cue);
        let voices = self.forward.as_deref()?.voice_count();
        (p.looping && only && voices == self.active.len()).then_some(RepeatMark {
            cue,
            step: item.step,
            count: item.count,
            at: first.started?,
            active: self.active.len(),
            timers: self.timers.len(),
        })
    }

    /// The GO `go` has something that plays (not paused) or runs its time.
    fn go_plays(&self, go: u64) -> bool {
        self.active.iter().any(|a| a.go == go && a.paused_at.is_none())
            || self.timers.iter().any(|t| t.go == go && t.paused.is_none())
            || self.fading.iter().any(|f| f.go == go && f.paused_at.is_none())
    }

    /// The cues the GO `go` holds: what runs of it, waits or moves.
    fn cues_of_go(&self, go: u64) -> Vec<CueId> {
        let mut cues: Vec<CueId> = (self.active.iter().filter(|a| a.go == go).map(|a| a.cue))
            .chain(self.timers.iter().filter(|t| t.go == go).map(|t| t.owner))
            .chain(self.fading.iter().filter(|f| f.go == go).map(|f| f.cue))
            .collect();
        cues.sort_unstable();
        cues.dedup();
        cues
    }

    /// Ends at once what the GO `go` started and what it is still to start.
    fn remove_go(&mut self, go: u64) {
        let voices: Vec<VoiceId> = self.active.iter().filter(|a| a.go == go).map(|a| a.voice).collect();
        for v in voices {
            self.send(|e| e.stop(v));
        }
        self.active.retain(|a| a.go != go);
        self.timers.retain(|t| t.go != go);
        self.end_fadings(|f| f.go == go);
        self.group_follows.retain(|f| f.go != go);
        self.end_ducks();
    }

    /// Takes out the running cues that move something or wait; the busses and sends they fade stay where they are.
    fn end_fadings(&mut self, which: impl Fn(&Fading) -> bool) -> Vec<Fading> {
        let (ended, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.fading).into_iter().partition(which);
        self.fading = kept;
        for bus in ended.iter().filter_map(|f| f.bus.as_ref()) {
            self.freeze_bus(bus);
        }
        for m in ended.iter().flat_map(|f| &f.moves).filter(|m| !m.over) {
            if let Held::Send(slot) = m.ramp {
                self.freeze_send(m.voice, slot);
            }
        }
        ended
    }

    /// When the next timer runs out or a fade or wait ends, of those that run.
    fn next_due(&self) -> Option<Instant> {
        let timers = self.timers.iter().filter(|t| t.paused.is_none()).map(|t| t.at);
        let fades = self.fading.iter().filter(|f| f.paused_at.is_none()).map(|f| f.started + f.duration);
        timers.chain(fades).min()
    }

    /// [`Action::Oops`]: what the last GO on the list started and still runs or waits to start fades out over the
    /// panic time (stops at once with none, or on a second oops while that fade runs); the playhead goes back to the
    /// GO's cue, if it is still in the list.
    fn oops(&mut self, now: Instant) {
        let Some((go, cue)) = self.last_list_go else { return };
        let again = self.oops_until.is_some_and(|(of, until)| of == go && now < until);
        let mut ids: Vec<CueId> = Vec::new();
        let mut add = |id: CueId| {
            if !ids.contains(&id) {
                ids.push(id);
            }
        };
        self.active.iter().filter(|a| a.go == go).for_each(|a| add(a.cue));
        self.fading.iter().filter(|f| f.go == go).for_each(|f| add(f.cue));
        self.timers.iter().filter(|t| t.go == go).for_each(|t| add(t.cue));
        self.group_follows.iter().filter(|f| f.go == go).for_each(|f| add(f.group));
        let fade = self.settings.panic_fade;
        self.oops_faded = ids.iter().flat_map(|id| self.with_descendants(*id)).collect();
        if again || fade <= 0.0 {
            self.oops_until = None;
            self.stop_hit(&self.cues_hit(ids), None);
        } else {
            self.oops_until = Some((go, now + secs(fade)));
            // What it would still start, and moves of volume, pan and rate cues, end now; what sounds (a group: anything
            // in it) fades out, each cue once.
            let sounds = |id: CueId| {
                let tree = self.with_descendants(id);
                self.active.iter().any(|a| a.go == go && tree.contains(&a.cue))
            };
            let (sounding, rest): (Vec<CueId>, Vec<CueId>) = ids.into_iter().partition(|id| sounds(*id));
            let inside_another = |id: &CueId| {
                sounding.iter().any(|other| other != id && self.with_descendants(*other).contains(id))
            };
            let fading: Vec<CueId> = sounding.iter().copied().filter(|id| !inside_another(id)).collect();
            self.stop_hit(&self.cues_hit(rest), None);
            for id in fading {
                self.fade_cue(id, Some(fade), now);
            }
        }
        if let Some(i) = self.show.index_of(cue) {
            self.set_playhead(i);
        }
    }

    /// FADE ALL over `time` seconds.
    fn fade_all(&mut self, time: f64, now: Instant) {
        self.cancel_all();
        let d = secs(time);
        self.active.iter_mut().for_each(|a| a.fade_to_stop(d, now));
        let c = self.curve(&self.settings.fade_all_curve);
        self.send(|e| e.fade_all(d, c));
    }

    /// Applies a remote control's value to a cue, a stopwatch or a bus. What is done to busses the engine is told by
    /// the next [`Runner::tick`], or before anything else is done, so of many moves in a row it only gets the last.
    pub fn control(&mut self, control: Control, now: Instant) {
        self.now = now;
        if !matches!(control, Control::BusLevel { .. } | Control::BusMute { .. } | Control::BusReset { .. }) {
            self.flush_busses();
        }
        match control {
            // One the show does not have (any more) is passed over, as an unknown stopwatch is.
            Control::BusLevel { bus, db, fade, relative } => self.move_bus(&bus, db, fade, relative),
            Control::BusMute { bus, muted } => {
                if self.show.bus(&bus).is_some() {
                    let muted = muted.unwrap_or_else(|| !self.faders.get(&bus).muted);
                    self.faders.set_muted(&bus, muted);
                }
            }
            Control::BusReset { bus } => self.faders.reset(bus.as_deref()),
            Control::FadeAll { time } => self.fade_all(time.max(0.0), now),
            Control::LoadAt { cue, secs } | Control::StartAt { cue, secs } => {
                let start = matches!(control, Control::StartAt { .. });
                if let Some(id) = cue.or_else(|| self.playhead_cue()) {
                    self.load_at(id, secs, start, now);
                }
            }
            Control::FadeCue { cue, time } => self.fade_cue(cue, Some(time.max(0.0)), now),
            Control::Volume { cue, db, fade, relative } => {
                let f = VolumeCue {
                    targets: Targets::Cues(vec![cue]),
                    action: if relative { VolumeAction::FadeBy } else { VolumeAction::FadeTo },
                    volume_db: Some(db),
                    duration: Some(fade),
                    curve: FadeCurve::default(),
                    sends: Vec::new(),
                    keep_level: false,
                };
                self.apply_volume(&self.cue_hit(cue), &f, None, now, Duration::ZERO);
            }
            Control::Pan { cue, pan, fade, relative } => {
                self.apply_pan(&self.cue_hit(cue), pan, relative, secs(fade), &FadeCurve::S_CURVE);
            }
            Control::Position { cue, to } => {
                let crossfade = self.engine.frames(JUMP_CROSSFADE);
                self.apply_position(&self.cue_hit(cue), to, crossfade, now);
            }
            Control::Reset { cue, fade } => {
                self.apply_reset(&self.cue_hit(cue), secs(fade));
            }
            Control::Rate { cue, rate, transpose, relative, fade } => {
                let set = SpeedSet { rate, transpose };
                self.apply_rate(&self.cue_hit(cue), set, relative, secs(fade), &FadeCurve::S_CURVE);
            }
            Control::Stopwatch { watch, action } => {
                if let Some(id) = stopwatch_named(&self.show, &watch).map(|w| w.id.clone()) {
                    self.stopwatch(&id, action, now);
                }
            }
        }
    }

    /// Starts, stops or resets one of the show's stopwatches (by id).
    pub fn stopwatch(&mut self, id: &str, action: StopwatchAction, now: Instant) {
        if !self.show.stopwatches.iter().any(|w| w.id == id) {
            return;
        }
        let w = self.stopwatches.entry(id.to_owned()).or_default();
        match action {
            StopwatchAction::Start => {
                w.since.get_or_insert(now);
            }
            StopwatchAction::Stop => *w = Watch { since: None, total: w.elapsed(now) },
            StopwatchAction::Reset => *w = Watch::default(),
            StopwatchAction::Restart => *w = Watch { since: Some(now), total: Duration::ZERO },
        }
    }

    /// Pauses or resumes the voices, pre-waits, playlist gaps, follow
    /// timers and fade/wait progress of the cues `ids` (`None` = all);
    /// their times stand still meanwhile.
    fn set_paused(&mut self, ids: Option<&[CueId]>, pause: bool, now: Instant) {
        let hit = |id: CueId| ids.is_none_or(|ids| ids.contains(&id));
        let mut voices = Vec::new();
        for a in self.active.iter_mut().filter(|a| hit(a.cue)) {
            match (pause, a.paused_at) {
                (true, None) => a.paused_at = Some(now),
                (false, Some(at)) => {
                    a.paused_at = None;
                    if let Some(started) = a.started.as_mut() {
                        *started += now.saturating_duration_since(at);
                    }
                }
                _ => continue,
            }
            voices.push(a.voice);
        }
        for t in self.timers.iter_mut().filter(|t| hit(t.owner)) {
            match (pause, t.paused) {
                (true, None) => t.paused = Some(t.at.saturating_duration_since(now)),
                (false, Some(left)) => (t.at, t.paused) = (now + left, None),
                _ => {}
            }
        }
        let mut held = Vec::new();
        for f in self.fading.iter_mut().filter(|f| hit(f.cue)) {
            match (pause, f.paused_at) {
                (true, None) => f.paused_at = Some(now),
                (false, Some(at)) => {
                    f.started += now.saturating_duration_since(at);
                    f.paused_at = None;
                }
                _ => continue,
            }
            held.extend(f.moves.iter().filter(|m| !m.over).copied());
        }
        // A fade to a stop and the move of a send stand with their voice, and with the cue that does them.
        let fades = self.fading.iter().filter(|f| f.paused_at.is_some()).flat_map(|f| &f.moves);
        let standing: Vec<(VoiceId, Held)> = fades.filter(|m| !m.over).map(|m| (m.voice, m.ramp)).collect();
        for a in &mut self.active {
            let (voice, paused) = (a.voice, a.paused_at.is_some());
            let held = |ramp| paused || standing.contains(&(voice, ramp));
            if let Some(left) = &mut a.fade_left {
                left.hold(held(Held::Gain), now);
            }
            for way in &mut a.send_ways {
                if let Way::Moves(left) = &mut way.way {
                    left.hold(held(Held::Send(way.slot)), now);
                }
            }
        }
        // The busses first: what plays on finds them where they should be. So do those a load ducks from now on.
        if !pause {
            self.release_held_effects(now);
            self.release_held_ducks();
        }
        self.hold_busses();
        for &v in &voices {
            self.send(|e| if pause { e.pause(v) } else { e.resume(v) });
        }
        if !pause {
            self.send_pending_moves(&voices);
        }
        // A paused volume or pan cue holds its move; the cues it moves play on.
        for Move { voice: v, ramp, .. } in held {
            if let Held::Send(slot) = ramp {
                self.tell_send(v, slot, SendTold::Hold(pause));
                continue;
            }
            self.send(|e| match ramp {
                Held::Gain => e.hold_fade(v, pause),
                Held::Pan => e.hold_pan(v, pause),
                Held::Speed => e.hold_speed(v, pause),
                Held::Send(_) => Ok(()),
            });
        }
    }

    /// True if anything of the cues `ids` (`None` = all) runs and is not paused.
    fn is_playing(&self, ids: Option<&[CueId]>) -> bool {
        let hit = |id: CueId| ids.is_none_or(|ids| ids.contains(&id));
        self.active.iter().any(|a| hit(a.cue) && a.paused_at.is_none())
            || self.timers.iter().any(|t| hit(t.owner) && t.paused.is_none())
            || self.fading.iter().any(|f| hit(f.cue) && f.paused_at.is_none())
    }

    /// A new GO number, starting with cue `id` (`direct`: see [`Runner::roots`]).
    fn new_go(&mut self, id: CueId, direct: bool) -> u64 {
        self.last_go_id += 1;
        if self.roots.len() == ROOTS_KEPT {
            self.roots.remove(0);
        }
        self.roots.push((self.last_go_id, id, direct));
        self.last_go_id
    }

    /// GO `go` was a direct start (see [`Runner::roots`]).
    fn is_direct_go(&self, go: u64) -> bool {
        self.roots.iter().any(|&(g, _, direct)| g == go && direct)
    }

    /// A GO or direct start of a cue that is paused, with nothing of it playing: resumes it together with what the
    /// GOs that started it started (its chain), whatever its second trigger. False if it is not paused so (nothing of
    /// it runs, or some of it still plays: then its second trigger applies).
    fn resume_paused(&mut self, id: CueId, now: Instant) -> bool {
        // A cue loaded to a time: what the load holds, also when the cue itself has ended by then.
        if let Some((go, cue)) = self.loaded
            && cue == id
        {
            self.loaded = None;
            let held = self.cues_of_go(go);
            // (Resumed some other way meanwhile, it is a running cue like any other.)
            if !held.is_empty() && !self.go_plays(go) {
                self.set_paused(Some(&held), false, now);
                return true;
            }
        }
        let ids = self.with_descendants(id);
        if !self.is_paused(&ids) || self.is_playing(Some(&ids)) {
            return false;
        }
        let mut gos: Vec<u64> = (self.active.iter().filter(|a| ids.contains(&a.cue)).map(|a| a.go))
            .chain(self.timers.iter().filter(|t| ids.contains(&t.owner)).map(|t| t.go))
            .chain(self.fading.iter().filter(|f| ids.contains(&f.cue)).map(|f| f.go))
            .collect();
        gos.sort_unstable();
        gos.dedup();
        // The load is resumed so as well (its cue may be a scene marker, which GO passes on).
        if self.loaded.is_some_and(|(go, _)| gos.contains(&go)) {
            self.loaded = None;
        }
        let mut chain: Vec<CueId> = (self.active.iter().filter(|a| gos.contains(&a.go)).map(|a| a.cue))
            .chain(self.timers.iter().filter(|t| gos.contains(&t.go)).map(|t| t.owner))
            .chain(self.fading.iter().filter(|f| gos.contains(&f.go)).map(|f| f.cue))
            .chain(ids)
            .collect();
        chain.sort_unstable();
        chain.dedup();
        self.set_paused(Some(&chain), false, now);
        true
    }

    /// A GO or direct start of a cue that is already running.
    fn second_trigger(&mut self, id: CueId, now: Instant, go: u64) {
        let Some(mode) = self.show.cue(id).map(|c| c.second_trigger) else { return };
        match mode {
            SecondTrigger::Ignore => {}
            SecondTrigger::Pause => self.handle(Action::TogglePauseCue(id), now),
            SecondTrigger::Stop => self.handle(Action::StopCue(id), now),
            SecondTrigger::FadeOut => self.fade_cue(id, None, now),
            SecondTrigger::Restart => {
                self.remove_now(&self.with_descendants(id));
                self.trigger(id, now, true, go);
            }
            SecondTrigger::ExitLoop { exit } => {
                self.exit_loops(&self.with_descendants(id), exit);
            }
            SecondTrigger::NextItem => self.skip_item(id, now),
        }
    }

    /// Stops the cues `ids` at once and forgets them, so nothing of them
    /// follows any more and they can start again right away.
    fn remove_now(&mut self, ids: &[CueId]) {
        self.timers.retain(|t| !ids.contains(&t.owner));
        self.end_moves(ids);
        self.group_follows.retain(|f| !ids.contains(&f.group));
        let voices: Vec<VoiceId> =
            self.active.iter().filter(|a| ids.contains(&a.cue)).map(|a| a.voice).collect();
        self.active.retain(|a| !ids.contains(&a.cue));
        for v in voices {
            self.send(|e| e.stop(v));
        }
        self.end_ducks_of(|duck| ids.contains(&duck.by));
    }

    /// Processes engine events and due timers. Call regularly (every few ms).
    pub fn tick(&mut self, now: Instant) {
        // Left over if a call panicked halfway (the show thread goes on):
        // nothing would be armed any more.
        (self.firing, self.goto_depth) = (0, 0);
        self.maybe_unheard.clear();
        if self.forward.is_none() {
            self.now = now;
        }
        if self.cache.poll() {
            // A file that failed to load may move arming on to the next item.
            self.arm();
        }
        if self.page_turned.is_some_and(|at| now.saturating_duration_since(at) >= PAGE_SETTLES) {
            self.page_turned = None;
            self.arm();
        }
        // Taken even when not reported, so they do not pile up.
        let mut underruns = self.cache.take_underruns(now);
        if !self.settings.underrun_warning {
            underruns.clear();
        }
        for (path, frames) in underruns {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let ms = frames * 1000 / self.engine.config().sample_rate.max(1) as u64;
            self.notices.push(Notice::Underrun { file: name, ms });
        }
        let events: Vec<Event> = match self.forward.as_deref_mut() {
            Some(virtual_engine) => virtual_engine.take_events(),
            None => self.engine.poll_events().collect(),
        };
        if frees_buffer(&events) {
            crate::trim::soon();
        }
        for event in events {
            match event {
                Event::Started(v) => {
                    let rate = self.engine.config().sample_rate as f64;
                    // One handed over by a fast-forward started back then.
                    if let Some(a) = self.active.iter_mut().find(|a| a.voice == v && a.started.is_none()) {
                        // Paused before it played, it starts when the pause
                        // began. Started from a position, the part before it
                        // counts as played, as after a jump (see `seek_voices`),
                        // so the time left and the follows are right.
                        let at = a.paused_at.unwrap_or(now);
                        let played = a.frame.saturating_sub(a.start_frame) as f64
                            / rate
                            / (a.rate_now as f64).max(0.01);
                        a.started = Some(at.checked_sub(secs(played)).unwrap_or(at));
                    }
                    self.preview_event(&Event::Started(v), now);
                }
                Event::Position { id, frame, gain, looping, pass, gap, pan, rate, pitch } => {
                    let per_sec = self.engine.config().sample_rate as f64 * (rate as f64).max(0.01);
                    if let Some(a) = self.active.iter_mut().find(|a| a.voice == id) {
                        let expected = (a.paused_at.is_none() && gap.is_none())
                            .then(|| a.frame as f64 + carried_on(a.frame_at, now) * per_sec);
                        let at = reported_at(expected, frame, per_sec, now);
                        (a.frame, a.gain, a.looping, a.pass, a.gap, a.pan_now) =
                            (frame, gain, looping, pass, gap, pan);
                        (a.rate_now, a.pitch_now, a.frame_at) = (rate, pitch, Some(at));
                    }
                    self.preview_event(&event, now);
                }
                Event::Frozen { id, ramp: Held::Send(slot), send, .. } => self.send_frozen(id, slot, send),
                Event::Frozen { id, ramp, envelope, pan, rate, pitch, .. } => {
                    self.frozen_at(id, ramp, envelope, pan, (rate, pitch));
                }
                Event::BusPeak { slot, left, right } => {
                    if let Some(bus) = self.slots.metered(slot, left > 0.0 || right > 0.0) {
                        self.meters.add(&MeterOf::Bus(bus.to_owned()), [left, right]);
                    }
                }
                Event::ChannelPeak { channel, peak } => {
                    self.meters.add(&MeterOf::Channel(channel + 1), [peak; 2]);
                }
                Event::BusFrozen { slot, gain } => self.bus_frozen(slot, gain),
                Event::DuckLevel { slot, level, down } => {
                    if let Some(cue) = self.ducks.cue_of(slot) {
                        let of = MeterOf::Key(cue);
                        self.meters.add_meter(&LevelMeter { of, left: level, right: level, down });
                    }
                }
                Event::DuckFree { slot } => self.duck_slot_free(slot),
                Event::InputPeak { slot, left, right } => {
                    if let Some(input) = self.inputs.metered(slot).filter(|input| self.inputs.has(input)) {
                        self.meters.add(&MeterOf::Input(input.to_owned()), [left, right]);
                    }
                }
                Event::InputLive { slot, live } => self.inputs.delivers(InputEngine::Main, slot, live),
                // (What it gives back is freed here.)
                Event::InputClosed { slot, .. } => self.inputs.closed(InputEngine::Main, slot),
                Event::NoStretcher(v) => {
                    if let Some(cue) =
                        self.active.iter().find(|a| a.voice == v).and_then(|a| self.show.cue(a.cue))
                    {
                        self.notices.push(Notice::TooManyStretchers { cue: CueName::of(cue) });
                    }
                }
                Event::Finished { id, .. } => {
                    self.preview_event(&event, now);
                    if let Some(i) = self.active.iter().position(|a| a.voice == id) {
                        let a = self.active.remove(i);
                        self.note_in_groups(a.cue, now);
                        self.follow_ended(&a, now);
                        if let (true, Some(item)) = (a.continues, a.item) {
                            self.next_item(a.cue, item.step + 1, a.carry(), now, a.go);
                        }
                    }
                }
                Event::Rejected { id, .. } => {
                    self.preview_event(&event, now);
                    self.notices.push(Notice::TooManyVoices);
                    // Like a broken cue, a rejected one must not break the chain.
                    if let Some(i) = self.active.iter().position(|a| a.voice == id) {
                        let a = self.active.remove(i);
                        self.note_in_groups(a.cue, now);
                        self.follow_ended(&a, now);
                        // The next item would be rejected as well.
                        if a.continues {
                            self.playlist_over(a.cue, now, a.go);
                        }
                    }
                }
                Event::NearEnd(v) => {
                    let Some(a) = self.active.iter_mut().find(|a| a.voice == v) else { continue };
                    if let Some((next, _)) = a.near_end.take() {
                        let go = a.go;
                        self.trigger(next, now, false, go);
                    }
                }
                Event::LoopExited { id, last } => {
                    let Some(a) = self.active.iter_mut().find(|a| a.voice == id) else { continue };
                    let Some(i) = a.on_exit.iter().position(|e| !e.all || last) else { continue };
                    let e = a.on_exit.remove(i);
                    self.fire_on_exit(e, now);
                }
            }
        }

        // The preview is not part of a fast-forward: it goes on with the live cache and time.
        if self.forward.is_none() {
            let preview_events: Vec<Event> =
                self.preview_engine.as_mut().map(|e| e.poll_events().collect()).unwrap_or_default();
            if frees_buffer(&preview_events) {
                crate::trim::soon();
            }
            for event in &preview_events {
                match *event {
                    Event::InputLive { slot, live } => self.inputs.delivers(InputEngine::Preview, slot, live),
                    Event::InputClosed { slot, .. } => self.inputs.closed(InputEngine::Preview, slot),
                    _ => {}
                }
                self.preview_event(event, now);
            }
            self.start_preview_when_loaded();
            self.end_loop_preview(now);
            // Nor are the engine's busses, and what it has still to be told of sends: the voices that use them are set
            // aside in one.
            self.tend_busses();
            self.tend_inputs();
        }

        // The earliest first: after a stall several are due.
        let mut caught_up = 0;
        while let Some((i, _)) = (self.timers.iter().enumerate())
            .filter(|(_, t)| t.paused.is_none() && t.at <= now)
            .min_by_key(|(_, t)| t.at)
        {
            let t = self.timers.remove(i);
            let at = if caught_up < CATCH_UP_TIMERS { caught_up_to(t.at, now) } else { now };
            caught_up += 1;
            let outer = std::mem::replace(&mut self.goto_depth, t.depth);
            match t.kind {
                TimerKind::Fire { direct, from } => {
                    self.start_chain(at, t.go, |r| r.fire(t.cue, at, t.go, direct, from));
                }
                TimerKind::Follow => self.trigger(t.cue, at, false, t.go),
                TimerKind::Item { step, carry } => {
                    self.next_items_from(t.cue, step, carry, t.go, None, at);
                }
            }
            self.goto_depth = outer;
            self.note_in_groups(t.cue, at);
        }
        // Orders of the playlists that have ended (or go on with no next item).
        let (active, timers) = (&self.active, &self.timers);
        self.orders.retain(|id, _| {
            active.iter().any(|a| a.cue == *id && (a.continues || a.continued))
                || timers.iter().any(|t| t.cue == *id && matches!(t.kind, TimerKind::Item { .. }))
        });
        // A volume, pan, rate or reset cue whose voices have all ended, or
        // are all moved by something newer, has nothing left to move, nor
        // has one whose bus is; wait cues (no voices) run their time. What
        // follows one keeps its time.
        let (active, faders) = (&self.active, &self.faders);
        let mut ended = Vec::new();
        self.fading.retain(|f| {
            let end = f.started + f.duration;
            let runs = f.paused_at.is_some() || now < end;
            let moves = f.goes_on(faders, |m| active.iter().any(|a| a.voice == m.voice));
            if !(runs && moves) {
                ended.push((f.cue, if runs { now } else { end }));
            }
            runs && moves
        });
        for (cue, at) in ended {
            self.note_in_groups(cue, at);
        }

        // Groups with auto-follow whose cues are all done.
        let (kept, done): (Vec<_>, Vec<_>) = std::mem::take(&mut self.group_follows)
            .into_iter()
            .partition(|f| self.is_running_inside(f.group));
        self.group_follows = kept;
        for f in done {
            self.start_next(f.group, f.next, caught_up_to(f.last, now), now, f.go);
        }
        self.end_ducks();
        if self.ducks.behind {
            self.sync_ducks(DuckWay::SMOOTH);
        }
        if !self.pending_moves.is_empty() {
            let active = &self.active;
            self.pending_moves.retain(|(v, _)| active.iter().any(|a| a.voice == *v));
        }
    }

    /// Something of cue `cue` started or ended at `at`: the groups it is in
    /// last that long at least.
    fn note_in_groups(&mut self, cue: CueId, at: Instant) {
        let show = &self.show;
        for f in &mut self.group_follows {
            if at > f.last && show.cue(f.group).is_some_and(|g| g.descendants().contains(&cue)) {
                f.last = at;
            }
        }
    }

    /// A voice that ended by itself (or never started) starts what still
    /// waits for it: its follow, and a near end or loop exit it never
    /// reported (it was jumped past), so the chain does not break.
    fn follow_ended(&mut self, a: &Active, now: Instant) {
        if let Some(next) = a.follow {
            self.start_next(a.cue, next, now, now, a.go);
        }
        if let Some((next, _)) = a.near_end {
            self.trigger(next, now, false, a.go);
        }
        for &e in &a.on_exit {
            self.fire_on_exit(e, now);
        }
    }

    /// Cue `after` ended at `at`: starts its next one, or sets the timer for
    /// it if it waits some time longer (pausing the cue that ended holds it).
    fn start_next(&mut self, after: CueId, next: Next, at: Instant, now: Instant, go: u64) {
        if next.wait.is_zero() {
            self.trigger(next.cue, at, false, go);
        } else {
            self.add_timer(now, Timer::new(at + next.wait, next.cue, TimerKind::Follow, after, go));
        }
    }

    /// Starts an exit-loop cue's next cue once one of its targets left the
    /// loop; the other targets no longer wait for it.
    fn fire_on_exit(&mut self, e: OnExit, now: Instant) {
        for a in &mut self.active {
            a.on_exit.retain(|o| o.exit != e.exit || o.go != e.go);
        }
        self.trigger(e.next, now, false, e.go);
    }

    /// Ducks whose cue no longer runs end.
    fn end_ducks(&mut self) {
        if self.ducks.is_empty() {
            return;
        }
        let (active, timers, fading, follows) =
            (&self.active, &self.timers, &self.fading, &self.group_follows);
        let over: Vec<CueId> = (self.ducks.iter())
            .filter(|duck| !still_ducks(duck.by, duck.tree(), active, timers, fading, follows))
            .map(|duck| duck.by)
            .collect();
        self.end_ducks_of(|duck| over.contains(&duck.by));
    }

    /// Ends the ducks of cues just cut off, so what the same chain starts next is not ducked by them any more. Not one
    /// whose cue is only starting: what it plays is still to come, or what cuts something off (`by`) is inside it.
    /// `stopped` are cues that lost what they only waited for, such as a playlist in a gap.
    fn end_cut_ducks(&mut self, by: Option<CueId>, stopped: &[CueId]) {
        if self.ducks.is_empty() {
            return;
        }
        let (active, timers, fading, follows) =
            (&self.active, &self.timers, &self.fading, &self.group_follows);
        let cut = |duck: &&Duck| {
            let tree = duck.tree();
            by.is_none_or(|by| !tree.contains(&by))
                && (active.iter().any(|a| tree.contains(&a.cue))
                    || stopped.iter().any(|id| tree.contains(id)))
                && !still_ducks(duck.by, tree, active, timers, fading, follows)
        };
        let over: Vec<CueId> = self.ducks.iter().filter(cut).map(|duck| duck.by).collect();
        self.end_ducks_of(|duck| over.contains(&duck.by));
    }

    /// Ends these ducks; what they lowered comes back over each one's time, to what the remaining ones ask for.
    fn end_ducks_of(&mut self, which: impl Fn(&Duck) -> bool) {
        let ended: Vec<CueId> = self.ducks.iter().filter(|duck| which(duck)).map(|duck| duck.by).collect();
        if ended.is_empty() {
            return;
        }
        for by in ended {
            if let Some(way) = self.ducks.end(by) {
                self.sync_ducks(way);
            }
        }
        self.end_gone_meters();
    }

    /// Brings the engine in line with the ducks there are; only what differs from what it was told is sent. A voice
    /// whose own duck changes moves by `way`.
    fn sync_ducks(&mut self, way: DuckWay) {
        // Nothing in a fast-forward ducks anything else in it.
        if self.forward.is_some() {
            return;
        }
        let known = std::mem::take(&mut self.ducks.behind);
        let mut failed = self.ducks.slots.tell(&mut self.engine).err();
        let mut waits = false;
        for a in &mut self.active {
            let wanted = self.ducks.wanted(a.cue, a.go, &a.busses, a.ducked);
            if wanted != a.ducked && self.engine.room() < ROOM_KEPT {
                waits = true;
                break;
            }
            if wanted.gain != a.ducked.gain {
                match self.engine.set_duck(a.voice, wanted.gain, way.time, way.curve) {
                    Ok(()) => a.ducked.gain = wanted.gain,
                    Err(e) => failed = Some(e),
                }
            }
            if (wanted.feeds, wanted.obeys) != (a.ducked.feeds, a.ducked.obeys) {
                match self.engine.set_duck_links(a.voice, wanted.feeds, wanted.obeys) {
                    Ok(()) => a.ducked = Ducked { gain: a.ducked.gain, ..wanted },
                    Err(e) => failed = Some(e),
                }
            }
        }
        // Told once; [`Runner::tick`] tries again.
        self.ducks.behind = waits || failed.is_some();
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }

    /// The engine has a duck slot free again.
    fn duck_slot_free(&mut self, slot: usize) {
        // (It has already taken it out of the voices' links.)
        for a in &mut self.active {
            a.ducked.feeds &= !(1 << slot);
            a.ducked.obeys &= !(1 << slot);
        }
        if let Some(way) = self.ducks.free(slot) {
            self.sync_ducks(way);
        }
    }

    /// How a cue with this effect ducks the others, if it does.
    fn lowering(&self, effect: &OthersEffect) -> Option<Lowering> {
        Lowering::of(effect, |curve| self.curve(curve), |time| self.engine.frames(time))
    }

    /// The cues of the show that duck the others.
    fn ducking_cues(&self) -> HashSet<CueId> {
        let ducks = |cue: &&Cue| {
            cue.others.as_ref().is_some_and(|others| others.effect == OthersAction::Duck) && cue.makes_sound()
        };
        self.show.all().into_iter().filter(ducks).map(|cue| cue.id).collect()
    }

    /// The ducks of the running cues follow edits, so threshold, reduction and times can be set by ear: one switched on
    /// (`before`: the cues that ducked before the edit) begins, one switched off ends. That of a deleted cue goes on.
    fn follow_duck_edits(&mut self, before: &HashSet<CueId>) {
        let after = self.ducking_cues();
        let running: Vec<CueId> = self.ducks.iter().map(|duck| duck.by).collect();
        let (show, gone) = (&self.show, |id| !after.contains(&id));
        let off: Vec<CueId> =
            running.iter().copied().filter(|id| gone(*id) && show.cue(*id).is_some()).collect();
        self.end_ducks_of(|duck| off.contains(&duck.by));
        for id in after {
            let Some(cue) = self.show.cue(id) else { continue };
            let Some(effect) = &cue.others else { continue };
            let Some(lowers) = self.lowering(effect) else { continue };
            let reach = Reach::of(&self.show, cue, effect.scope);
            if running.contains(&id) {
                if let Some(way) = self.ducks.change(reach, lowers) {
                    self.sync_ducks(way);
                }
            } else if !before.contains(&id) {
                self.duck_from_now(reach, lowers);
            }
        }
        if !running.is_empty() {
            // Those keys that are gone, and what other busses, scopes and reductions make of the rest.
            self.end_gone_meters();
            self.sync_ducks(DuckWay::SMOOTH);
        }
    }

    /// Lets the cue of `reach` duck from now on if it runs already.
    fn duck_from_now(&mut self, reach: Reach, lowers: Lowering) {
        let Some(go) = self.go_running(reach.cue(), reach.tree()) else { return };
        let held = self.loaded.is_some_and(|(loaded, _)| loaded == go) && !self.go_plays(go);
        let way = self.ducks.start(reach, lowers, go, held, self.now, true);
        self.sync_ducks(way);
    }

    /// The cue `id` plays on after all, having faded out for an exclusive cue: it ducks again, if it ducks, and so do
    /// the groups around it.
    fn resume_duck(&mut self, id: CueId) {
        let mut next = self.show.cue(id).cloned();
        while let Some(cue) = next {
            next = self.show.parent(cue.id).cloned();
            if self.ducks.iter().any(|duck| duck.by == cue.id) {
                continue;
            }
            let Some(effect) = self.effect_on_others(&cue) else { continue };
            let Some(lowers) = self.lowering(&effect) else { continue };
            self.duck_from_now(Reach::of(&self.show, &cue, effect.scope), lowers);
        }
    }

    /// The last GO that started something of the running cue `id`, with `tree` inside it; none if it does not run or
    /// waits to start.
    fn go_running(&self, id: CueId, tree: &HashSet<CueId>) -> Option<u64> {
        let waits = |t: &Timer| t.cue == id && matches!(t.kind, TimerKind::Fire { .. });
        if self.timers.iter().any(waits)
            || !still_ducks(id, tree, &self.active, &self.timers, &self.fading, &self.group_follows)
        {
            return None;
        }
        (self.active.iter().filter(|a| tree.contains(&a.cue)).map(|a| a.go))
            .chain(self.timers.iter().filter(|t| tree.contains(&t.cue)).map(|t| t.go))
            .chain(self.fading.iter().filter(|f| tree.contains(&f.cue)).map(|f| f.go))
            .chain(self.group_follows.iter().filter(|f| f.group == id).map(|f| f.go))
            .max()
    }

    /// What a load holds ducks the others once it plays (whatever played it on).
    fn release_held_ducks(&mut self) {
        let held: HashSet<u64> = self.ducks.iter().filter(|duck| duck.held).map(|duck| duck.go).collect();
        let playing: HashSet<u64> = held.into_iter().filter(|go| self.go_plays(*go)).collect();
        while let Some(way) = self.ducks.release_held(|go| playing.contains(&go)) {
            self.sync_ducks(way);
        }
    }

    /// Seconds a voice has played (pauses left out).
    fn elapsed(&self, a: &Active, now: Instant) -> f64 {
        let until = a.paused_at.unwrap_or(now);
        a.started.map_or(0.0, |s| until.saturating_duration_since(s).as_secs_f64())
    }

    /// The file frame a voice plays at `now`, and the frames it moves per
    /// second (0 while it stands). The engine reports positions some 30
    /// times a second and they are read a little late, so a bar drawn from
    /// them alone would stutter: a voice playing straight through follows
    /// the clock, as its times do; any other goes on from the last report.
    fn position(&self, a: &Active, now: Instant) -> (f64, f64) {
        let rate = self.engine.config().sample_rate as f64;
        let moves = a.started.is_some() && a.paused_at.is_none() && a.gap.is_none();
        let per_sec = if moves { rate * (a.rate_now as f64).max(0.01) } else { 0.0 };
        let reported = a.frame as f64 + carried_on(a.frame_at, now) * per_sec;
        let straight = a.started.is_some() && a.loops.is_empty() && !a.speed_moved;
        let clock = a.start_frame as f64 + self.elapsed(a, now) * rate * (a.rate_now as f64).max(0.01);
        // Apart after a gap in the sound (a slow disk, a lost device).
        let frame = match straight && (clock - reported).abs() < POSITION_SLACK * rate {
            true => clock,
            false => reported,
        };
        (frame, per_sec)
    }

    /// Seconds until a voice ends: by itself ([`Runner::remaining_in_file`])
    /// or with the fade-out to a stop under way.
    fn remaining(&self, a: &Active, now: Instant) -> Option<f64> {
        let in_file = self.remaining_in_file(a, now);
        match a.fade_left.map(|left| left.at(now).as_secs_f64()) {
            Some(fade) => Some(in_file.map_or(fade, |left| left.min(fade))),
            None => in_file,
        }
    }

    /// Seconds (real time, at the rate of now) until a voice ends by itself; `None`
    /// while a vamp or endless loop is open, and for a live cue without a duration. A counted loop counts all its
    /// passes, or up to the end of the one it is on once it was left early.
    fn remaining_in_file(&self, a: &Active, now: Instant) -> Option<f64> {
        let rate = self.engine.config().sample_rate as f64;
        let speed = (a.rate_now as f64).max(0.01);
        let range_frames = a.end_frame.saturating_sub(a.start_frame).max(1);
        let range = range_frames as f64 / rate / speed;
        // A pass and the gap before the next one (the loop over the range).
        let shift = a.loops.first().map_or(0, |l| l.shift(self.engine.frames(LOOP_CROSSFADE)));
        let period_frames = (range_frames as i64 + shift).max(1) as usize;
        let period = period_frames as f64 / rate / speed;
        let remaining = if a.exits < a.open_loops || a.is_endless() {
            None
        } else if a.open_loops > 0 {
            // Told to leave: the rest of the file from the current position.
            Some(a.end_frame.saturating_sub(a.frame) as f64 / rate / speed)
        } else if a.speed_moved || a.cut_short {
            // The rate changed on the way, or a counted loop was left early
            // (its passes no longer follow from the clock): from the
            // position, the passes still to come, at the rate of now.
            let left =
                a.end_frame.saturating_sub(a.frame) as f64 + a.passes_left() as f64 * period_frames as f64;
            let since = match (a.paused_at, a.frame_at) {
                (None, Some(at)) => now.saturating_duration_since(at).as_secs_f64(),
                _ => 0.0,
            };
            Some(left / rate / speed - since)
        } else {
            match a.loop_mode {
                Repeat::Times(n) => Some(range + period * (n.max(1) - 1) as f64 - self.elapsed(a, now)),
                _ => Some(range - self.elapsed(a, now)),
            }
        };
        remaining.map(|r| r.max(0.0))
    }

    /// The cue GO `go` started first; `or` if it is no longer known.
    fn root(&self, go: u64, or: CueId) -> CueId {
        self.roots.iter().find(|(g, ..)| *g == go).map_or(or, |r| r.1)
    }

    /// The next cue of each running chain, with what it waits for.
    fn following(&self, now: Instant) -> Vec<FollowState> {
        let mut out: Vec<FollowState> = Vec::new();
        for t in self.timers.iter().filter(|t| t.kind == TimerKind::Follow) {
            out.push(FollowState {
                cue: t.cue,
                after: t.owner,
                root: self.root(t.go, t.owner),
                paused: t.paused.is_some(),
                remaining: Some(
                    t.paused.unwrap_or_else(|| t.at.saturating_duration_since(now)).as_secs_f64(),
                ),
            });
        }
        for a in &self.active {
            let state = |cue: CueId, remaining: Option<f64>| FollowState {
                cue,
                after: a.cue,
                root: self.root(a.go, a.cue),
                paused: a.paused_at.is_some(),
                remaining,
            };
            if let Some(next) = a.follow {
                let wait = next.wait.as_secs_f64();
                out.push(state(next.cue, self.remaining(a, now).map(|r| r + wait)));
            }
            if let Some((next, lead)) = a.near_end {
                out.push(state(next, self.remaining(a, now).map(|r| (r - lead).max(0.0))));
            }
            out.extend(
                a.on_exit
                    .iter()
                    .map(|e| FollowState { root: self.root(e.go, e.exit), ..state(e.next, None) }),
            );
        }
        for &GroupFollow { group, next, go, .. } in &self.group_follows {
            // The group ends with the last of its voices.
            let inside = self.with_descendants(group);
            let voices: Vec<&Active> = self.active.iter().filter(|a| inside.contains(&a.cue)).collect();
            let remaining = voices
                .iter()
                .map(|a| self.remaining(a, now))
                .try_fold(0.0, |most: f64, r| Some(most.max(r?)));
            out.push(FollowState {
                cue: next.cue,
                after: group,
                root: self.root(go, group),
                paused: !voices.is_empty() && voices.iter().all(|a| a.paused_at.is_some()),
                remaining: remaining.map(|r| r + next.wait.as_secs_f64()),
            });
        }
        let mut seen = HashSet::new();
        out.retain(|f| seen.insert(f.cue));
        out
    }

    pub fn state(&self, now: Instant) -> State {
        let rate = self.engine.config().sample_rate as f64;
        let active = self
            .active
            .iter()
            .map(|a| {
                let elapsed = self.elapsed(a, now);
                let range = a.end_frame.saturating_sub(a.start_frame).max(1) as f64;
                let (progress, per_sec) = if a.is_endless() {
                    (1.0, 0.0)
                } else {
                    let (frame, per_sec) = self.position(a, now);
                    ((frame - a.start_frame as f64) / range, per_sec)
                };
                ActiveState {
                    cue: a.cue,
                    elapsed,
                    remaining: self.remaining(a, now),
                    progress: progress.clamp(0.0, 1.0) as f32,
                    progress_per_sec: (per_sec / range) as f32,
                    level_db: gain_to_db(a.gain),
                    pan: a.pan_now,
                    rate: a.rate_now * 100.0,
                    transpose: {
                        // The pitch beyond what the rate does to it.
                        let follows = !a.speed_set.over(a.speed).preserve_pitch;
                        let shift = if follows { a.pitch_now / a.rate_now.max(0.01) } else { a.pitch_now };
                        let semitones = 12.0 * shift.max(0.01).log2();
                        if semitones.abs() < 1e-3 { 0.0 } else { semitones }
                    },
                    looping: a.looping,
                    item: a.item.map(|item| item.state()),
                    has_next: a.item.is_some() && a.continues && (!a.stopping || a.paused_at.is_some()),
                    pass: a.pass.and_then(|p| {
                        let region = a.loops.get(p.index)?;
                        Some(PassState {
                            pass: p.pass,
                            // Left early, the pass it is on is the last.
                            count: if a.cut_short {
                                Some(p.pass)
                            } else {
                                region.repeats.map(|r| r.saturating_add(1))
                            },
                            vamp: a.vamps.then_some(p.index + 1),
                        })
                    }),
                    loop_gap: a.gap.zip(a.pass).and_then(|(left, p)| {
                        let total = a.loops.get(p.index)?.gap().max(1);
                        // Real time since the report, so it counts down smoothly.
                        let since = match (a.paused_at, a.frame_at) {
                            (None, Some(at)) => now.saturating_duration_since(at).as_secs_f64(),
                            _ => 0.0,
                        };
                        let speed = (a.rate_now as f64).max(0.01);
                        let remaining = (left as f64 / rate / speed - since).max(0.0);
                        let done = total as f64 - remaining * rate * speed;
                        Some(LoopGapState {
                            remaining,
                            progress: (done / total as f64).clamp(0.0, 1.0) as f32,
                            progress_per_sec: match a.paused_at {
                                None => (rate * speed / total as f64) as f32,
                                Some(_) => 0.0,
                            },
                        })
                    }),
                    paused: a.paused_at.is_some(),
                    loading: a.loading && a.started.is_none(),
                    fading_out: a.fade_left.map(|_| match a.continues {
                        true => FadeOut::NextItem,
                        false => FadeOut::Stop,
                    }),
                    live: a.live.as_ref().map(|live| LiveState {
                        dry: live.lost
                            || self.inputs.heard_problem(&live.input, &self.settings.input_routing).is_some(),
                    }),
                }
            })
            .collect();
        let waiting = self
            .timers
            .iter()
            .filter(|t| matches!(t.kind, TimerKind::Fire { .. }))
            .map(|t| WaitingState {
                cue: t.cue,
                remaining: t.paused.unwrap_or_else(|| t.at.saturating_duration_since(now)).as_secs_f64(),
                paused: t.paused.is_some(),
                root: self.root(t.go, t.cue),
            })
            .collect();
        let gaps = self
            .timers
            .iter()
            .filter_map(|t| match (&t.kind, self.show.cue(t.cue).map(|c| &c.kind)) {
                (&TimerKind::Item { step, .. }, Some(CueKind::Playlist(p))) => {
                    let count = p.items.len();
                    Some(GapState {
                        cue: t.cue,
                        remaining: t
                            .paused
                            .unwrap_or_else(|| t.at.saturating_duration_since(now))
                            .as_secs_f64(),
                        next: Item { step, file: step_file(self.orders.get(&t.cue), step, count)?, count }
                            .state(),
                        paused: t.paused.is_some(),
                    })
                }
                _ => None,
            })
            .collect();
        let fading = self
            .fading
            .iter()
            .map(|f| {
                let elapsed = f.paused_at.unwrap_or(now).saturating_duration_since(f.started).min(f.duration);
                FadingState {
                    cue: f.cue,
                    elapsed: elapsed.as_secs_f64(),
                    remaining: (f.duration - elapsed).as_secs_f64(),
                    progress: (elapsed.as_secs_f64() / f.duration.as_secs_f64().max(f64::MIN_POSITIVE))
                        as f32,
                    progress_per_sec: match f.paused_at {
                        None => f.duration.as_secs_f64().max(f64::MIN_POSITIVE).recip() as f32,
                        Some(_) => 0.0,
                    },
                    paused: f.paused_at.is_some(),
                }
            })
            .collect();
        let preview = self.preview.as_ref().map(|p| {
            // A live input is played at the rate of the engine it is in.
            let rate = match (&p.input, &self.preview_engine) {
                (Some(_), Some(engine)) => f64::from(engine.config().sample_rate),
                _ => rate,
            };
            let range = p.end_frame.saturating_sub(p.start_frame).max(1) as f64;
            let per_sec = if p.started.is_some() { rate * (p.rate as f64).max(0.01) } else { 0.0 };
            let frame =
                (p.frame as f64 + carried_on(p.frame_at, now) * per_sec).min(p.end_frame.max(p.frame) as f64);
            PreviewState {
                cue: p.cue,
                playing: p.voice.is_some(),
                elapsed: p.started.map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f64()),
                progress: ((frame - p.start_frame as f64) / range).clamp(0.0, 1.0) as f32,
                progress_per_sec: (per_sec / range) as f32,
                position: frame / rate,
            }
        });
        State {
            playhead: self.playhead_cue(),
            active,
            waiting,
            fading,
            gaps,
            preview,
            go_rejected: self.go_rejected,
            any_paused: self.active.iter().any(|a| a.paused_at.is_some())
                || self.timers.iter().any(|t| t.paused.is_some())
                || self.fading.iter().any(|f| f.paused_at.is_some()),
            repeat: self.playhead.and_then(|i| match self.show.cues[i].repeat {
                Repeat::Off => None,
                Repeat::Times(n) => Some(RepeatState { done: self.repeat_done, count: Some(n) }),
                Repeat::Forever => Some(RepeatState { done: self.repeat_done, count: None }),
            }),
            following: self.following(now),
            page: self.page(),
            busses: self.bus_states(now),
            stopwatches: self
                .show
                .stopwatches
                .iter()
                .map(|w| {
                    let watch = self.stopwatches.get(&w.id).copied().unwrap_or_default();
                    let elapsed = watch.elapsed(now).as_secs_f64();
                    StopwatchState {
                        id: w.id.clone(),
                        elapsed: elapsed.floor() as i64,
                        // The tolerance keeps a countdown that just started at its start time.
                        remaining: w.countdown.map(|from| (from - elapsed - 1e-6).ceil() as i64),
                        running: watch.since.is_some(),
                    }
                })
                .collect(),
        }
    }

    /// A GO now would come too soon after the last one: counts it as refused.
    fn go_locked_out(&mut self, now: Instant) -> bool {
        let lockout = secs(self.settings.go_lockout);
        let locked = self.last_go.is_some_and(|last| now.saturating_duration_since(last) < lockout);
        if locked {
            self.go_rejected = self.go_rejected.wrapping_add(1);
        }
        locked
    }

    fn go(&mut self, now: Instant) {
        if self.go_locked_out(now) {
            return;
        }
        self.last_go = Some(now);
        // A panic after this GO fades again, also what it starts.
        self.panic_until = None;
        let Some(i) = self.playhead else { return };
        let cue = &self.show.cues[i];
        let (id, passes, restarts) = (cue.id, cue.repeat, cue.second_trigger == SecondTrigger::Restart);
        // A GO that plays a load on is the GO an oops takes back.
        let load = self.loaded.filter(|&(go, cue)| cue == id && !self.go_plays(go));
        if passes != Repeat::Off {
            // Only a GO that starts the cue anew is a pass; on the running
            // cue the others (fade, stop, pause, ignore) are its second
            // trigger, and the playhead stays. A cue fading out to a stop
            // starts anew.
            if self.resume_paused(id, now) {
                if load.is_some() && self.loaded.is_none() {
                    self.last_list_go = load;
                }
                return;
            }
            if !restarts && self.is_running_tree(id) && !self.is_fading_out(id) {
                self.second_trigger(id, now, 0);
                return;
            }
            self.repeat_done += 1;
            if passes == Repeat::Forever || matches!(passes, Repeat::Times(n) if self.repeat_done < n) {
                let go = self.new_go(id, false);
                self.last_list_go = Some((go, id));
                self.trigger(id, now, true, go);
                self.arm();
                return;
            }
        }
        let go = self.new_go(id, false);
        self.last_list_go = Some((go, id));
        self.go_on(i, now, go, true);
        if load.is_some() && self.loaded.is_none() {
            self.last_list_go = load;
        }
    }

    /// Starts top-level cue `index` as GO `go` does, with the playhead set
    /// beforehand to the cue after the chain this starts (so a go-to cue in
    /// the chain can move it elsewhere).
    fn go_on(&mut self, index: usize, now: Instant, go: u64, direct: bool) {
        let Some(index) = self.show.playable_from(index) else { return };
        // A chain runs on past scene markers, and past disarmed cues as they go on themselves.
        let mut last = index;
        while self.show.cues[last].follow.active
            && let Some(next) = (last + 1..self.show.cues.len()).find(|&i| !self.show.cues[i].is_scene())
        {
            last = next;
        }
        // Not `set_playhead`: arming from there now would drop the files
        // about to start.
        self.move_playhead(last + 1);
        self.trigger(self.show.cues[index].id, now, direct, go);
        self.arm();
    }

    /// Starts a cue, honouring its pre-wait, as part of GO `go`. `direct`:
    /// by a GO or a direct start (hotkey, OSC, MIDI), not by a chain or a
    /// group.
    fn trigger(&mut self, id: CueId, now: Instant, direct: bool, go: u64) {
        self.trigger_from(id, now, direct, go, None);
    }

    /// Like [`Runner::trigger`]; a sound cue plays from `from` instead of its
    /// start position.
    fn trigger_from(&mut self, id: CueId, now: Instant, direct: bool, go: u64, from: Option<StartFrom>) {
        self.start_chain(now, go, |r| r.start_one(id, now, direct, go, from));
    }

    /// Starts a first cue by `first` and the ones that follow at once, each
    /// returned by the one before: one after the other, as a long chain
    /// started by recursion would overflow the stack.
    fn start_chain(&mut self, now: Instant, go: u64, first: impl FnOnce(&mut Self) -> Option<CueId>) {
        self.firing += 1;
        let mut next = first(self);
        while let Some(id) = next {
            next = self.start_one(id, now, false, go, None);
        }
        self.firing -= 1;
        if self.firing == 0 {
            for id in std::mem::take(&mut self.maybe_unheard) {
                self.tell_unheard(id);
            }
        }
        // What the cues continue to is loaded while they play. Not before
        // the whole group is fired: a later cue in it may not have set the
        // timer yet that keeps its successors armed.
        self.arm();
    }

    /// One cue of a chain (see [`Runner::trigger_from`]); returns the next
    /// one if it starts at once.
    fn start_one(
        &mut self,
        id: CueId,
        now: Instant,
        direct: bool,
        go: u64,
        from: Option<StartFrom>,
    ) -> Option<CueId> {
        // A GO on a cue fading out to a stop breaks the fade off and starts
        // the cue again from the top, whatever its second trigger; so does its
        // chain on a cue that an oops fades out.
        if (direct || self.oops_faded.contains(&id)) && self.is_fading_out(id) {
            self.remove_now(&self.with_descendants(id));
        }
        if direct && self.loaded.is_some_and(|(_, cue)| cue == id) && self.resume_paused(id, now) {
            return None;
        }
        let cue = self.show.cue(id)?;
        // A scene marker is only a heading: starting it does nothing.
        if cue.is_scene() {
            return None;
        }
        // A cue runs at most once at a time; the running cue list can show it only once.
        if self.is_running_tree(id) {
            if direct {
                if !self.resume_paused(id, now) {
                    self.second_trigger(id, now, go);
                }
                return None;
            }
            self.notices.push(Notice::AlreadyRunning { cue: CueName::of(cue) });
            // Like a broken cue, a blocked one must not break the chain; at
            // later points the running instance carries it on.
            return match self.follow_of(cue) {
                Some((next, FollowWhen::Start)) => Some(next),
                _ => None,
            };
        }
        if cue.disarmed {
            if direct {
                self.notices.push(Notice::Disarmed { cue: CueName::of(cue) });
                return None;
            }
            return self.pass_disarmed(id, now, go);
        }
        if cue.pre_wait > 0.0 {
            let kind = TimerKind::Fire { direct, from };
            self.add_timer(now, Timer::new(now + secs(cue.pre_wait), id, kind, id, go));
            None
        } else {
            self.fire(id, now, go, direct, from)
        }
    }

    /// A chain at the disarmed cue `id`: returns the cue it goes on to if that starts at once, or sets the timer for
    /// it. The waits of the disarmed cue stay, so what follows in time with its start does not come early; what the cue
    /// itself would have taken is left out.
    fn pass_disarmed(&mut self, id: CueId, now: Instant, go: u64) -> Option<CueId> {
        let cue = self.show.cue(id)?;
        let (next, at) = self.follow_of(cue)?;
        let wait = match at {
            FollowWhen::After { secs } | FollowWhen::AfterEnd { secs } => secs,
            _ => 0.0,
        };
        let wait = secs(cue.pre_wait) + secs(wait);
        if wait.is_zero() {
            return Some(next);
        }
        self.add_timer(now, Timer::new(now + wait, next, TimerKind::Follow, id, go));
        None
    }

    /// Sets timer `t`; one due at once keeps the go-to/start nesting.
    fn add_timer(&mut self, now: Instant, mut t: Timer) {
        if t.at <= now {
            t.depth = self.goto_depth;
        }
        self.timers.push(t);
    }

    /// The cue `cue` starts by itself, and when (see [`effective_at`]).
    fn follow_of(&self, cue: &Cue) -> Option<(CueId, FollowWhen)> {
        if !cue.follow.active {
            return None;
        }
        Some((self.show.next_after(cue.id)?, effective_at(cue)))
    }

    /// Whether the cue is playing, waiting for its pre-wait or fading.
    fn is_running(&self, id: CueId) -> bool {
        self.active.iter().any(|a| a.cue == id)
            || self.fading.iter().any(|f| f.cue == id)
            || self.timers.iter().any(|t| t.cue == id && t.kind != TimerKind::Follow)
    }

    /// Running itself or (a group) anything inside it, or waiting to follow.
    fn is_running_tree(&self, id: CueId) -> bool {
        self.is_running(id) || self.group_follows.iter().any(|f| f.group == id) || self.is_running_inside(id)
    }

    /// Whether anything inside group `id` runs or is still to come by a
    /// follow timer (a post-wait may outlast the cue before it).
    fn is_running_inside(&self, id: CueId) -> bool {
        let inside = self.show.cue(id).map(Cue::descendants).unwrap_or_default();
        inside.iter().any(|d| self.is_running(*d)) || self.timers.iter().any(|t| inside.contains(&t.cue))
    }

    /// Everything of the cue (a group: of its cues) is fading out to a stop
    /// (its fade out, FADE ALL, panic, an exclusive cue): voices only, all
    /// of them stopping, nothing left to start.
    fn is_fading_out(&self, id: CueId) -> bool {
        let ids = self.with_descendants(id);
        self.only_stopping(&ids) && !self.group_follows.iter().any(|f| ids.contains(&f.group))
    }

    /// Of the cues `ids` only voices are left, all of them on their way to a
    /// stop.
    fn only_stopping(&self, ids: &[CueId]) -> bool {
        let mut voices = self.active.iter().filter(|a| ids.contains(&a.cue)).peekable();
        voices.peek().is_some()
            // A playlist item fading out for the next one is no end.
            && voices.all(|a| a.stopping && !a.continues)
            && !self.fading.iter().any(|f| ids.contains(&f.cue))
            && !self.timers.iter().any(|t| ids.contains(&t.cue) && t.kind != TimerKind::Follow)
    }

    /// The cue and everything inside it (a group's cues).
    fn with_descendants(&self, id: CueId) -> Vec<CueId> {
        std::iter::once(id).chain(self.show.cue(id).map(Cue::descendants).unwrap_or_default()).collect()
    }

    /// What the cue does, its pre-wait over; returns the next one if it
    /// starts at once.
    fn fire(
        &mut self,
        id: CueId,
        now: Instant,
        go: u64,
        direct: bool,
        from: Option<StartFrom>,
    ) -> Option<CueId> {
        let cue = self.show.cue(id).cloned()?;
        if self.forward.is_some() {
            self.fired.push((id, now));
        }
        let follow = self.follow_of(&cue);
        // The point the next cue waits for, if the cue's own mechanics measure it.
        let (end_next, near_end) = match follow {
            Some((next, FollowWhen::BeforeEnd { secs })) => (None, Some((next, secs.clamp(0.0, MAX_SECS)))),
            _ => (at_end(follow), None),
        };
        // The cue is over at once (or broke): what waits for its end starts now.
        let mut ended = false;
        self.affect_others(&cue, now, go);

        match &cue.kind {
            CueKind::Playlist(_) => {
                self.begin_order(id);
                if !self.start_items_from(id, 0, Carry::default(), go, None) {
                    ended = true;
                } else if self.forward.is_none() {
                    self.tell_unheard(id);
                }
            }
            CueKind::Group(g) => {
                match g.mode {
                    GroupMode::All => g.cues.iter().for_each(|c| self.trigger(c.id, now, false, go)),
                    GroupMode::Sequence => {
                        if let Some(first) = g.cues.first() {
                            self.trigger(first.id, now, false, go);
                        }
                    }
                }
                // The end waits until nothing in the group runs (see `tick`).
                if let Some(next) = end_next {
                    self.group_follows.push(GroupFollow { group: id, next, go, last: now });
                }
            }
            CueKind::Sound(s) if s.is_placeholder() => {
                self.notices.push(Notice::Placeholder { cue: CueName::of(&cue) });
                // Like a broken cue: the chain goes on.
                ended = true;
            }
            CueKind::Sound(s) => {
                let lead = near_end.map(|(_, lead)| lead);
                match self.start_sound(
                    id,
                    s,
                    &CueName::of(&cue),
                    None,
                    SpeedSet::default(),
                    &[],
                    go,
                    lead,
                    from,
                    None,
                ) {
                    Ok(()) => {
                        if let Some(a) = self.active.last_mut() {
                            (a.follow, a.near_end) = (end_next, near_end);
                        }
                        if self.forward.is_none() {
                            self.tell_unheard(id);
                        }
                    }
                    Err(e) => {
                        self.notices.push(Notice::CueFailed { cue: CueName::of(&cue), item: None, error: e });
                        // A broken cue must not break the chain.
                        ended = true;
                    }
                }
            }
            CueKind::Live(live) => {
                let lead = near_end.map(|(_, lead)| lead);
                match self.start_live(id, live, go, lead, from) {
                    Ok(true) => {
                        if let Some(a) = self.active.last_mut() {
                            (a.follow, a.near_end) = (end_next, near_end);
                        }
                        if self.forward.is_none() {
                            self.tell_unheard(id);
                            self.tell_dry(id);
                        }
                    }
                    Ok(false) => ended = true,
                    Err(e) => {
                        self.notices.push(Notice::CueFailed { cue: CueName::of(&cue), item: None, error: e });
                        ended = true;
                    }
                }
            }
            CueKind::Volume(f) if let Some(bus) = f.fades_bus() => {
                let duration = self.fade_bus(id, bus, f, now, go);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Volume(f) => {
                let hit = self.hit(id, &f.targets);
                let (duration, voices) = self.apply_volume(&hit, f, Some(id), now, Duration::ZERO);
                self.fading_for(id, now, go, duration, voices);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Pan(p) => {
                let hit = self.hit(id, &p.targets);
                let voices = self.apply_pan(&hit, p.pan, p.relative, secs(p.duration), &p.curve);
                let duration = self.moving(&voices, p.duration);
                self.fading_for(id, now, go, duration, voices.into_iter().map(|v| (v, Held::Pan)).collect());
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Rate(r) => {
                let hit = self.hit(id, &r.targets);
                let set = SpeedSet { rate: r.rate, transpose: r.transpose };
                let voices = self.apply_rate(&hit, set, r.relative, secs(r.duration), &r.curve);
                let duration = self.moving(&voices, r.duration);
                self.fading_for(
                    id,
                    now,
                    go,
                    duration,
                    voices.into_iter().map(|v| (v, Held::Speed)).collect(),
                );
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Reset(r) => {
                let hit = self.hit(id, &r.targets);
                let voices = self.apply_reset(&hit, secs(r.duration));
                let moved: Vec<VoiceId> = voices.iter().map(|(v, _)| *v).collect();
                let duration = self.moving(&moved, r.duration);
                self.fading_for(id, now, go, duration, voices);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::StartStop(c) => {
                let hit = self.hit(id, &c.targets);
                match c.action {
                    StartStopAction::Start => self.start_hit(&cue, &hit, StartFrom::of(c), now, go),
                    StartStopAction::Stop => self.stop_hit(&hit, Some(id)),
                }
                ended = true;
            }
            CueKind::Pause(c) => {
                let hit = self.hit(id, &c.targets);
                self.pause_hit(&hit, c.action, now);
                ended = true;
            }
            CueKind::Position(c) => {
                let hit = self.hit(id, &c.targets);
                let crossfade =
                    self.engine.frames(Duration::from_secs_f64(c.crossfade_ms.clamp(0.0, 1e4) / 1e3));
                self.apply_position(&hit, c.to, crossfade, now);
                ended = true;
            }
            // A fast-forward leaves the stopwatches alone until it is over (see `Runner::load_at`).
            CueKind::Stopwatch(_) if self.forward.is_some() => ended = true,
            CueKind::Stopwatch(w) => {
                match &w.stopwatch {
                    None => self.notices.push(Notice::NoStopwatchChosen { cue: CueName::of(&cue) }),
                    Some(watch) if !self.show.stopwatches.iter().any(|s| &s.id == watch) => {
                        self.notices.push(Notice::StopwatchMissing { cue: CueName::of(&cue) });
                    }
                    Some(watch) => self.stopwatch(&watch.clone(), w.action, now),
                }
                ended = true;
            }
            CueKind::ExitLoop(d) => {
                let hit = self.hit(id, &d.targets);
                let ids = self.hit_cues(&hit);
                let voices = self.exit_loops(&ids, d.exit);
                match follow {
                    Some((next, FollowWhen::LoopExit { of })) => {
                        // A cue no longer in the target counts as any target.
                        let of = of.filter(|of| ids.contains(of));
                        let exit = OnExit { exit: id, next, all: d.exit.level == LoopLevel::All, go };
                        let mut waiting = false;
                        for a in self.active.iter_mut().filter(|a| voices.contains(&a.voice)) {
                            if of.is_none_or(|of| a.cue == of) {
                                a.on_exit.push(exit);
                                waiting = true;
                            }
                        }
                        // Nothing to leave: the chain goes on at once.
                        if !waiting {
                            return Some(next);
                        }
                    }
                    _ => ended = true,
                }
            }
            // A fast-forward passes them by: a burst of what they would have sent is no rehearsal.
            CueKind::Osc(_) | CueKind::Midi(_) if self.forward.is_some() => ended = true,
            CueKind::Osc(o) => {
                if let Err(e) = self.send_osc(o) {
                    self.notices.push(Notice::CueFailed { cue: CueName::of(&cue), item: None, error: e });
                }
                ended = true;
            }
            CueKind::Midi(m) => {
                if let Err(e) = self.send_midi(&CueName::of(&cue), m) {
                    self.notices.push(Notice::CueFailed { cue: CueName::of(&cue), item: None, error: e });
                }
                ended = true;
            }
            CueKind::Wait(w) => {
                let duration = secs(w.duration);
                if duration.is_zero() {
                    ended = true;
                } else {
                    self.fading_for(id, now, go, duration, Vec::new());
                    self.follow_at_end(id, now, duration, end_next, near_end, go);
                }
            }
            CueKind::GoTo(g) => {
                self.go_to(&cue, g, now, go, direct);
                ended = true;
            }
            // Never fired (see `trigger_from`).
            CueKind::Scene(_) => ended = true,
        }

        self.schedule_follow(&cue, follow, ended, now, go)
    }

    /// How long a pan, rate or reset cue of `duration` seconds runs: not at
    /// all if none of the voices it moves plays on (none at all, or all
    /// paused: the engine applies the end value to those at once).
    fn moving(&self, voices: &[VoiceId], duration: f64) -> Duration {
        let playing = self.active.iter().any(|a| a.paused_at.is_none() && voices.contains(&a.voice));
        if playing { secs(duration) } else { Duration::ZERO }
    }

    /// Shows a cue with a duration (volume, pan, rate, reset, wait) as
    /// running for it; a pause holds the moves of `voices`.
    fn fading_for(
        &mut self,
        cue: CueId,
        now: Instant,
        go: u64,
        duration: Duration,
        voices: Vec<(VoiceId, Held)>,
    ) {
        if !duration.is_zero() {
            let moves = voices.into_iter().map(|(voice, ramp)| Move { voice, ramp, over: false }).collect();
            self.fading.push(Fading { cue, started: now, duration, paused_at: None, moves, bus: None, go });
        }
    }

    /// Returns the next cue if it starts together with this one, or sets a
    /// timer for the points measured from its start; `ended`: the cue is
    /// already over, so the points at its end are now too. The rest is up to
    /// the cue's own mechanics (see [`Runner::fire`]).
    fn schedule_follow(
        &mut self,
        cue: &Cue,
        follow: Option<(CueId, FollowWhen)>,
        ended: bool,
        now: Instant,
        go: u64,
    ) -> Option<CueId> {
        let (next, at) = follow?;
        let delay = match at {
            FollowWhen::Start => None,
            FollowWhen::After { secs: after } => Some(after),
            FollowWhen::AfterFadeIn => Some(match &cue.kind {
                CueKind::Sound(s) => s.fade_in,
                CueKind::Live(l) => l.fade_in,
                CueKind::Playlist(p) => p.fade_in,
                _ => 0.0,
            }),
            FollowWhen::LoopExit { .. } => return None,
            FollowWhen::AfterEnd { secs: after } if ended => Some(after).filter(|after| *after > 0.0),
            _ if ended => None,
            _ => return None,
        };
        let Some(delay) = delay else { return Some(next) };
        // The cue is the timer's owner, so pausing it holds the time.
        self.add_timer(now, Timer::new(now + secs(delay), next, TimerKind::Follow, cue.id, go));
        None
    }

    /// The next cue of a fade or wait cue, at its end, `near_end` seconds
    /// before or as long after as `end_next` waits.
    fn follow_at_end(
        &mut self,
        id: CueId,
        now: Instant,
        duration: Duration,
        end_next: Option<Next>,
        near_end: Option<(CueId, f64)>,
        go: u64,
    ) {
        let (next, delay) = match (end_next, near_end) {
            (Some(next), _) => (next.cue, duration + next.wait),
            (_, Some((next, lead))) => (next, duration.saturating_sub(secs(lead))),
            _ => return,
        };
        self.add_timer(now, Timer::new(now + delay, next, TimerKind::Follow, id, go));
    }

    /// Moves the playhead to a go-to cue's target, or starts the target as
    /// a GO on it would (with this GO, so an exclusive target spares the
    /// chain that led here).
    fn go_to(&mut self, cue: &Cue, g: &GoToCue, now: Instant, go: u64, direct: bool) {
        let Some(target) = g.target else {
            self.notices.push(Notice::NoTarget { cue: CueName::of(cue) });
            return;
        };
        let Some(index) = self.show.index_of(target) else {
            // Only top-level cues can be jumped to; a cue inside a group is not.
            self.notices.push(match self.show.cue(target) {
                Some(inner) => Notice::TargetInGroup { cue: CueName::of(cue), target: CueName::of(inner) },
                None => Notice::TargetMissing { cue: CueName::of(cue) },
            });
            return;
        };
        if !g.start {
            self.move_playhead(index);
            return;
        }
        if self.endless == Some((go, now)) {
            return;
        }
        if self.goto_depth >= GOTO_DEPTH {
            self.endless = Some((go, now));
            self.notices.push(Notice::GotoLoop { cue: CueName::of(cue) });
            return;
        }
        self.goto_depth += 1;
        self.go_on(index, now, go, direct);
        self.goto_depth -= 1;
    }

    /// What cue `cue` does to the others when it starts. The show's setting stands in only for top-level cues; a
    /// group's cues act on the others by a setting of their own.
    fn effect_on_others(&self, cue: &Cue) -> Option<OthersEffect> {
        let top = self.show.index_of(cue.id).is_some();
        let effect = cue.others.clone().or_else(|| top.then(|| self.show.exclusive.effect()))?;
        (effect.effect != OthersAction::None && cue.makes_sound()).then_some(effect)
    }

    /// Applies a starting cue's effect on the others: the cues of another GO, outside its own tree (sharing a bus with
    /// it or the soundboard only, if so set).
    fn affect_others(&mut self, cue: &Cue, now: Instant, go: u64) {
        let Some(effect) = self.effect_on_others(cue) else { return };
        let Some(lowers) = self.lowering(&effect) else { return self.fade_others(cue, &effect, now, go) };
        let reach = Reach::of(&self.show, cue, effect.scope);
        let way = self.ducks.start(reach, lowers, go, false, now, self.forward.is_none());
        self.sync_ducks(way);
    }

    /// Fades out and stops the others that run, over the effect's time.
    fn fade_others(&mut self, cue: &Cue, effect: &OthersEffect, now: Instant, go: u64) {
        let reach = Reach::of(&self.show, cue, effect.scope);
        let hit =
            |others: &[BusSend], other_go: u64, other: CueId| other_go != go && reach.hits(other, others);
        let fade = secs(effect.fade);
        let (voices, mut cues): (Vec<VoiceId>, Vec<CueId>) = self
            .active
            .iter_mut()
            .filter(|a| !a.excluded && hit(&a.busses, a.go, a.cue))
            .map(|a| {
                a.excluded = true;
                a.fade_to_stop(fade, now);
                (cancel_follow(a), a.cue)
            })
            .unzip();
        // Their chains end with them, post-waits included.
        self.timers.retain(|t| t.kind != TimerKind::Follow || !cues.contains(&t.owner));
        // Playlists waiting in a gap stop as well.
        let show = &self.show;
        self.timers.retain(|t| {
            let stops = gap_busses(show, t).is_some_and(|busses| hit(&busses, t.go, t.cue));
            if stops {
                cues.push(t.cue);
            }
            !stops
        });
        self.end_group_chains(&cues, Some(cue.id));
        let c = self.curve(&effect.curve());
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, fade, c));
        }
        self.end_cut_ducks(Some(cue.id), &cues);
    }

    /// Plays a sound cue (or playlist item) as part of GO `go`, at `volume`
    /// and with `speed_set` (a rate cue's, for the next playlist item)
    /// instead of its own if given, with `live_sends` (a volume cue's, also
    /// for that) in place of those of its sends that are still the same, from `from` (seconds in cue time, within
    /// start–end) instead of its start; the engine reports when `near_end`
    /// seconds (real time) are left.
    #[allow(clippy::too_many_arguments)]
    fn start_sound(
        &mut self,
        id: CueId,
        s: &SoundCue,
        name: &CueName,
        volume: Option<f64>,
        speed_set: SpeedSet,
        live_sends: &[LiveSend],
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
        paused: Option<Instant>,
    ) -> Result<(), Detail> {
        let path = jq_show::paths::resolve(&self.media_dir, &s.file);
        if self.importing.contains(&path) {
            return Err(Detail::RunnerStillCopying);
        }
        let (file, loaded_now) =
            self.cache.get_now(&path).map_err(|e| Detail::RunnerFileNotLoadable { error: Box::new(e) })?;
        // With parts the voice plays the file arranged: all below in cue frames.
        let buffer = parts::cue_buffer(s, file);
        // Cues started directly cannot all be armed (no trigger to tell by,
        // or no memory left), so for them this is only reported along with disk underruns.
        if loaded_now && (!self.is_direct_go(go) || self.settings.underrun_warning) {
            self.notices.push(Notice::NotPreloaded { cue: name.clone() });
        }

        self.start_voice(id, s, buffer, path, volume, speed_set, live_sends, go, near_end, from, paused)
    }

    /// Plays a live cue as part of GO `go`, at once, whatever its input does: a voice on a slot nothing comes from is
    /// silent, and joins in when something does. `from` counts as elapsed already. False if its duration is over by
    /// then, so there is nothing to play.
    fn start_live(
        &mut self,
        id: CueId,
        live: &LiveCue,
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
    ) -> Result<bool, Detail> {
        let elapsed = from.map_or(0.0, |from| from.secs.max(0.0));
        if live.length().is_some_and(|length| elapsed >= length) {
            return Ok(false);
        }
        let slot = self.inputs.slot(&live.input, InputEngine::Main);
        let buffer = AudioBuffer::live(self.engine.config().sample_rate, slot, AudioBuffer::ENDLESS);
        let (s, buffer) = (inputs::as_sound(live), Arc::new(buffer));
        let (speed, path) = (SpeedSet::default(), PathBuf::new());
        self.start_voice(id, &s, buffer, path, None, speed, &[], go, near_end, from, None)?;
        if let Some(a) = self.active.last_mut() {
            a.live = Some(LiveVoice { input: live.input.clone(), lost: slot == inputs::NO_SLOT });
        }
        Ok(true)
    }

    /// The part of [`Runner::start_sound`] that does not depend on where the sound comes from: `buffer`, of the file
    /// `path`.
    #[allow(clippy::too_many_arguments)]
    fn start_voice(
        &mut self,
        id: CueId,
        s: &SoundCue,
        buffer: Arc<AudioBuffer>,
        path: PathBuf,
        volume: Option<f64>,
        speed_set: SpeedSet,
        live_sends: &[LiveSend],
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
        paused: Option<Instant>,
    ) -> Result<(), Detail> {
        let rate = self.engine.config().sample_rate as f64;
        let frames = |secs: f64| (secs.clamp(0.0, MAX_SECS) * rate).round() as usize;
        let start = frames(s.start);
        let end = s.end.map_or(buffer.frames(), frames).min(buffer.frames());
        let loops = loop_regions(s, start, end, frames);
        let open_loops = loops.iter().filter(|l| l.repeats.is_none()).count();
        let kept_loops = loops.clone();
        let mut marks: Vec<usize> = s.marks.iter().map(|&m| frames(m)).collect();
        marks.sort_unstable();
        // Vamps before it count as passed. A start behind the file's end stays
        // there, which the engine refuses.
        let play_from = from.map_or(start, |f| frames(f.secs).min(end).max(start));
        let passed = loops.iter().filter(|l| l.repeats.is_none() && l.end <= play_from).count();
        let mut p = VoiceParams::new(buffer);
        p.start = play_from;
        p.end = Some(end);
        p.loops = loops.into();
        p.marks = marks.into();
        let normalize_db = normalize_of(s);
        let base_db = self.level_db(s.volume_db, normalize_db);
        p.gain = db_to_gain(volume.map_or(base_db, |v| self.level_db(v, normalize_db)) as f32);
        // Started later in the file by a start cue: fading in there, or as the file does from its start.
        let (fade_in, fade_in_at) = match from {
            Some(StartFrom { fade: StartFade::Here, fade_in, .. }) => {
                (fade_in.unwrap_or(s.fade_in), play_from)
            }
            _ => (s.fade_in, start),
        };
        p.fade_in_frames = self.engine.frames(secs(fade_in));
        p.fade_in_at = fade_in_at;
        p.fade_in_curve = self.curve(&s.curves.fade_in);
        p.end_fade_curve = self.curve(&s.curves.fade_out);
        p.end_fade_frames = if s.end_fade { self.engine.frames(secs(s.fade_out)) } else { 0 };
        p.end_blend_frames = self.engine.frames(END_BLEND);
        p.pan = s.pan.clamp(-1.0, 1.0) as f32;
        p.loop_crossfade_frames = self.engine.frames(LOOP_CROSSFADE);
        let busses = self.show.heard_sends(&s.busses);
        let live_sends: Vec<LiveSend> =
            live_sends.iter().filter(|live| busses.contains(&live.own)).cloned().collect();
        let sends = self.slots.sends(&self.show, &busses, &live_sends);
        p.out = VoiceOut::Busses(sends);
        p.notify_before_end = near_end.map(frames);
        p.wait_frames = self.engine.frames(START_WAIT) as usize;
        let speed = speed_set.over(s.speed);
        let (rate_factor, pitch_factor) = speed.factors();
        (p.rate, p.pitch) = (rate_factor as f32, pitch_factor as f32);
        p.paused = paused.is_some();
        let loading = !ready_at(&p.buffer, play_from);
        // Ducked from its first frame on by what runs already.
        let ducked = self.ducks.wanted(id, go, &busses, Ducked::default());
        (p.duck, p.feeds, p.obeys) = (ducked.gain, ducked.feeds, ducked.obeys);

        // A fast-forward's voice starts when its time has got to, from where it plays (see `Event::Started`).
        let mut started = None;
        let voice = match self.forward.as_deref_mut() {
            Some(virtual_engine) => {
                self.engine.validate(&p).map_err(|e| e.detail())?;
                let played = (play_from - start) as f64 / rate / f64::from(p.rate).max(0.01);
                let now = paused.unwrap_or(virtual_engine.now());
                started = Some(now.checked_sub(secs(played)).unwrap_or(now));
                virtual_engine.play(p, path)
            }
            None => self.engine.play(p).map_err(|e| e.detail())?,
        };
        self.active.push(Active {
            cue: id,
            voice,
            busses,
            live_sends,
            sends,
            send_ways: Vec::new(),
            fade_out: s.fade_out,
            start_frame: start,
            end_frame: end,
            loop_mode: s.loop_mode,
            loops: kept_loops,
            open_loops,
            exits: passed,
            cut_short: false,
            started,
            loading,
            frame: play_from,
            gain: 0.0,
            // A loop over the whole range loops from the first frame; vamps
            // report it once playback reaches them.
            looping: s.vamps.is_empty() && s.loop_mode.repeats() != Some(0),
            pass: None,
            gap: None,
            vamps: !s.vamps.is_empty(),
            follow: None,
            near_end: None,
            on_exit: Vec::new(),
            live: None,
            item: None,
            continues: false,
            continued: false,
            level: None,
            pan_set: None,
            pan_offset: false,
            pan_now: s.pan.clamp(-1.0, 1.0) as f32,
            speed_set,
            rate_offset: false,
            speed: s.speed,
            rate_now: rate_factor as f32,
            pitch_now: pitch_factor as f32,
            speed_moved: false,
            frame_at: None,
            stopping: false,
            fade_left: None,
            frozen: Vec::new(),
            normalize_db,
            part_db: s.loudest_part_db(),
            base_db,
            trim_db: 0.0,
            pan: s.pan,
            go,
            paused_at: paused,
            excluded: false,
            ducked,
        });
        Ok(())
    }

    /// After a playlist item: step `step` (after the gap), the next pass's
    /// first when repeating; past the last item the playlist is done.
    fn next_item(&mut self, id: CueId, step: usize, carry: Carry, now: Instant, go: u64) {
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return };
        if step >= p.items.len() && !p.looping {
            return;
        }
        if p.gap > 0.0 {
            let at = now + secs(p.gap);
            self.add_timer(now, Timer::new(at, id, TimerKind::Item { step, carry }, id, go));
        } else {
            self.next_items_from(id, step, carry, go, None, now);
        }
    }

    /// [`Action::NextItem`]: fades out the item playlist `id` plays (its
    /// end starts the next one after the gap), or ends its gap now. Paused,
    /// the next item starts at once, paused at its start.
    fn skip_item(&mut self, id: CueId, now: Instant) {
        let gap = self.timers.iter().position(|t| t.cue == id && matches!(t.kind, TimerKind::Item { .. }));
        if let Some(i) = gap {
            let t = self.timers.remove(i);
            if let TimerKind::Item { step, carry } = t.kind {
                self.next_items_from(id, step, carry, t.go, t.paused.map(|_| now), now);
            }
            return;
        }
        let Some(i) = self.active.iter().position(|a| {
            a.cue == id && a.item.is_some() && a.continues && (!a.stopping || a.paused_at.is_some())
        }) else {
            return;
        };
        if self.active[i].paused_at.is_some() {
            // Its voice is silent already: it ends at once, and so does the gap.
            let a = self.active.remove(i);
            self.send(|e| e.stop(a.voice));
            let Some(item) = a.item else { return };
            self.next_items_from(id, item.step + 1, a.carry(), a.go, Some(now), now);
            return;
        }
        let a = &mut self.active[i];
        // Stopping, so that a reset or "fade to" leaves the fade alone.
        let (voice, fade) = (a.voice, secs(a.fade_out));
        a.fade_to_stop(fade, now);
        self.take_over(voice, Held::Gain);
        if !fade.is_zero() {
            let c = self.curve(&self.settings.fade_all_curve);
            self.send(|e| e.fade_out(voice, fade, c));
        } else {
            self.send(|e| e.stop(voice));
        }
    }

    /// Makes the shuffled orders reproducible.
    #[cfg(test)]
    pub(crate) fn seed_shuffle(&mut self, seed: u64) {
        self.rng = fastrand::Rng::with_seed(seed);
        self.drawn.clear();
        self.arm();
    }

    /// A playlist starts: shuffled, in the order drawn for it (or a new one).
    fn begin_order(&mut self, id: CueId) {
        self.orders.remove(&id);
        let drawn = self.drawn.remove(&id);
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return };
        let order = drawn.filter(|order| order.fits(p)).or_else(|| Order::draw(p, &mut self.rng));
        if let Some(order) = order {
            self.orders.insert(id, order);
        }
    }

    /// The engine curve of a show curve, with its floor at the show's minimum level, which is silence anyway.
    fn curve(&self, curve: &FadeCurve) -> Curve {
        curve_from(curve, self.show.level_limits.min_db)
    }

    /// Smoothly in dB: what the operator sets back or keeps playing, which has no curve of its own.
    fn smooth(&self) -> Curve {
        self.curve(&FadeCurve::DECIBEL_S)
    }

    /// The level a cue volume plays at with a normalization offset, within
    /// the show's limits; [`SILENCE_DB`] for silence.
    fn level_db(&self, volume_db: f64, normalize_db: f64) -> f64 {
        self.show.level_limits.level(volume_db, normalize_db).unwrap_or(SILENCE_DB)
    }

    /// Goes on with a playlist's items from step `from` on, as
    /// [`Runner::start_items_from`]; if none can start, the playlist is over
    /// (a broken cue must not break the chain).
    fn next_items_from(
        &mut self,
        id: CueId,
        from: usize,
        carry: Carry,
        go: u64,
        paused: Option<Instant>,
        now: Instant,
    ) {
        if self.start_items_from(id, from, carry, go, paused) {
            return;
        }
        self.playlist_over(id, now, go);
    }

    /// The playlist ended before its last item: that one would have carried
    /// the next cue waiting for the end, so it starts (or its wait) here.
    fn playlist_over(&mut self, id: CueId, now: Instant, go: u64) {
        let follow = self.show.cue(id).and_then(|cue| self.follow_of(cue));
        if let Some((next, FollowWhen::BeforeEnd { .. })) = follow {
            self.trigger(next, now, false, go);
        } else if let Some(next) = at_end(follow) {
            self.start_next(id, next, now, now, go);
        }
    }

    /// Starts the first playable item from step `from` on; a broken file is
    /// reported and skipped. Returns false if none could start. `paused`:
    /// it starts paused (since then), silent at its start.
    fn start_items_from(
        &mut self,
        id: CueId,
        from: usize,
        carry: Carry,
        go: u64,
        paused: Option<Instant>,
    ) -> bool {
        let Some(cue) = self.show.cue(id).cloned() else { return false };
        let CueKind::Playlist(p) = &cue.kind else { return false };
        let count = p.items.len();
        // Far enough for the items tried here and the next one armed.
        if let Some(order) = self.orders.get_mut(&id) {
            order.reach(from + 2 * count, &mut self.rng);
        }
        let tries = if p.looping { count } else { count.saturating_sub(from) };
        for step in from..from + tries {
            let Some(file) = step_file(self.orders.get(&id), step, count) else { break };
            let Some(mut item) = p.item(file) else { continue };
            // The item's gain plays like a normalization offset, below the
            // playlist's volume: it stays through fades and volume edits.
            let (offset_db, own_pan) = item_offset_pan(p, file);
            (item.volume_db, item.normalize_db) = (p.volume_db, Some(offset_db));
            let pan_set = carry.pan.or(carry.pan_by.map(|by| (own_pan + by).clamp(-1.0, 1.0)));
            item.pan = pan_set.unwrap_or(own_pan);
            let mut speed = carry.speed;
            if let Some(by) = carry.rate_by {
                speed.rate = Some((item.speed.rate + by).clamp(RATE_MIN, RATE_MAX));
            }
            // The points at the end wait for the playlist's last item.
            let last = step + 1 == count && !p.looping;
            let follow = self.follow_of(&cue).filter(|_| last);
            let near_end = match follow {
                Some((next, FollowWhen::BeforeEnd { secs })) => Some((next, secs.clamp(0.0, MAX_SECS))),
                _ => None,
            };
            let lead = near_end.map(|(_, lead)| lead);
            let (name, live) = (CueName::of(&cue), &carry.sends);
            match self.start_sound(id, &item, &name, carry.level, speed, live, go, lead, None, paused) {
                Ok(()) => {
                    if let Some(a) = self.active.last_mut() {
                        (a.item, a.continues) = (Some(Item { step, file, count }), !last);
                        // Live edits compare against the item's own pan.
                        (a.level, a.pan_set, a.pan) = (carry.level, pan_set, own_pan);
                        (a.pan_offset, a.rate_offset) =
                            (carry.pan.is_none() && pan_set.is_some(), carry.rate_by.is_some());
                        a.near_end = near_end;
                        if let Some(next) = at_end(follow) {
                            a.follow = Some(next);
                        }
                    }
                    self.arm();
                    return true;
                }
                Err(e) => self.notices.push(Notice::CueFailed {
                    cue: CueName::of(&cue),
                    item: Some(file + 1),
                    error: e,
                }),
            }
        }
        false
    }

    /// What the targets of control cue `id` resolve to.
    fn hit(&self, id: CueId, targets: &Targets) -> Hit {
        match targets {
            Targets::All(_) => Hit::All,
            Targets::Bus { bus } => Hit::Bus(bus.clone()),
            chosen => self.cues_hit(self.show.chosen_targets(id, chosen)),
        }
    }

    /// One cue and everything inside it.
    fn cue_hit(&self, id: CueId) -> Hit {
        self.cues_hit(vec![id])
    }

    fn cues_hit(&self, targets: Vec<CueId>) -> Hit {
        // A group as target means everything inside it.
        let ids = targets.iter().flat_map(|id| self.with_descendants(*id)).collect();
        Hit::Cues { targets, ids }
    }

    /// The cues a hit means: the chosen ones with what is inside them, or
    /// all running cues or those that go to one bus.
    fn hit_cues(&self, hit: &Hit) -> Vec<CueId> {
        match hit {
            Hit::Cues { ids, .. } => ids.clone(),
            _ => {
                let mut ids: Vec<CueId> =
                    self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)).map(|a| a.cue).collect();
                ids.dedup();
                ids
            }
        }
    }

    /// Ends what the cues `ids` have not started yet, their waits and the
    /// moves of volume, pan, rate and reset cues under way.
    fn drop_pending(&mut self, ids: &[CueId]) {
        self.timers.retain(|t| !ids.contains(&t.cue) && !ids.contains(&t.owner));
        self.group_follows.retain(|f| !ids.contains(&f.group));
        self.end_moves(ids);
    }

    /// Ends the running volume, pan, rate, reset and wait cues among `ids`:
    /// what they move stays where it is, also on its way to a stop (the voice
    /// then plays on).
    fn end_moves(&mut self, ids: &[CueId]) {
        let ended = self.end_fadings(|f| ids.contains(&f.cue));
        for m in ended.into_iter().flat_map(|f| f.moves).filter(|m| !m.over) {
            // Ended by `end_fadings`.
            if matches!(m.ramp, Held::Send(_)) {
                continue;
            }
            let Some(a) = self.active.iter_mut().find(|a| a.voice == m.voice) else { continue };
            let back = (m.ramp == Held::Gain && a.excluded).then_some(a.cue);
            if m.ramp == Held::Gain {
                a.keep();
            }
            if !a.frozen.contains(&m.ramp) {
                a.frozen.push(m.ramp);
            }
            self.send(|e| e.freeze(m.voice, m.ramp));
            if let Some(cue) = back {
                self.resume_duck(cue);
            }
        }
    }

    /// Breaks off the fade-outs to a stop of the cues `ids` (see
    /// [`Action::KeepCue`]); an item fading to the next one goes on doing so.
    fn keep(&mut self, ids: &[CueId]) {
        let limits = self.show.level_limits;
        let mut resumed = Vec::new();
        let back: Vec<(VoiceId, f32)> = self
            .active
            .iter_mut()
            .filter(|a| ids.contains(&a.cue) && a.fade_left.is_some() && !a.continues)
            .map(|a| {
                if a.excluded {
                    resumed.push(a.cue);
                }
                a.keep();
                (
                    a.voice,
                    a.level.map_or_else(
                        || own_gain(a),
                        |db| level_gain(&limits, db, a.normalize_db, envelope_trim_db(a)),
                    ),
                )
            })
            .collect();
        if back.is_empty() {
            return;
        }
        // As after a GO: something plays on again, which a panic fades.
        self.panic_until = None;
        let c = self.smooth();
        for (v, gain) in back {
            self.take_over(v, Held::Gain);
            self.send(|e| e.ramp(v, gain, KEEP_FADE, c, false));
        }
        for cue in resumed {
            self.resume_duck(cue);
        }
    }

    /// Something new moves `ramp` of voice `voice` (or stops it): the cues
    /// that moved it no longer hold or end that move.
    fn take_over(&mut self, voice: VoiceId, ramp: Held) {
        for m in self.fading.iter_mut().flat_map(|f| &mut f.moves) {
            m.over |= m.voice == voice && m.ramp == ramp;
        }
        if let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) {
            a.frozen.retain(|r| *r != ramp);
        }
    }

    /// A move of voice `voice` was ended at these values (`speed`: rate and
    /// pitch): they count as set by the cue that moved it, except where they
    /// are the cue's own.
    fn frozen_at(&mut self, voice: VoiceId, ramp: Held, envelope: f32, pan: f32, speed: (f32, f32)) {
        let show = &self.show;
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return };
        // Moved again meanwhile: that move's value counts.
        if !a.frozen.contains(&ramp) {
            return;
        }
        let unless_own = |set: f64, own: f64, near: f64| ((set - own).abs() > near).then_some(set);
        match ramp {
            Held::Gain => {
                let volume = gain_to_db(envelope) as f64 + envelope_trim_db(a) - a.normalize_db;
                a.level = unless_own(volume, own_volume(show, a), 0.01);
            }
            Held::Pan => a.pan_set = unless_own(pan as f64, own_pan(show, a), 1e-3),
            Held::Speed => {
                let own = a.speed.clamped();
                let (rate, pitch) = (speed.0 as f64, speed.1 as f64);
                let shift = if own.preserve_pitch { pitch } else { pitch / rate.max(0.01) };
                a.speed_set = SpeedSet {
                    rate: unless_own(rate * 100.0, own.rate, 0.01),
                    transpose: unless_own(12.0 * shift.max(0.01).log2(), own.transpose, 1e-3),
                };
            }
            // See `send_frozen`.
            Held::Send(_) => {}
        }
    }

    /// Ends what the hit cues have not started yet (pre-waits, a group's
    /// later cues, playlist gaps), like a stopped cue.
    fn stop_pending(&mut self, hit: &Hit) {
        match hit {
            Hit::Cues { ids, .. } => self.drop_pending(ids),
            _ => {
                // Playlists waiting in a gap stop as well.
                let show = &self.show;
                self.timers.retain(|t| gap_busses(show, t).is_none_or(|busses| !hit.hits(t.cue, &busses)));
            }
        }
    }

    /// Their chains end with the voices of these cues, post-waits included.
    fn end_chains(&mut self, voices: &[VoiceId]) {
        let cues: Vec<CueId> =
            self.active.iter().filter(|a| voices.contains(&a.voice)).map(|a| a.cue).collect();
        self.timers.retain(|t| t.kind != TimerKind::Follow || !cues.contains(&t.owner));
    }

    /// The hit cues that run or have something still to come, so that a stop
    /// ends something.
    fn still_going(&self, hit: &Hit) -> Vec<CueId> {
        if let Hit::Cues { ids, .. } = hit {
            let waits = |id: CueId| self.timers.iter().any(|t| t.cue == id || t.owner == id);
            return ids.iter().copied().filter(|id| self.is_running(*id) || waits(*id)).collect();
        }
        let in_gap = |t: &&Timer| gap_busses(&self.show, t).is_some_and(|busses| hit.hits(t.cue, &busses));
        let gaps = self.timers.iter().filter(in_gap);
        self.hit_cues(hit).into_iter().chain(gaps.map(|t| t.cue)).collect()
    }

    /// Groups in which the stop of the cues `stopped` leaves nothing but
    /// voices on their way to a stop start no next cue either. A stop by one
    /// of the group's own cues (`by`) is part of its course: it goes on.
    fn end_group_chains(&mut self, stopped: &[CueId], by: Option<CueId>) {
        /// The groups with what is inside them, inner ones first.
        fn groups<'a>(cues: impl IntoIterator<Item = &'a Cue>, out: &mut Vec<(CueId, Vec<CueId>)>) {
            for cue in cues {
                if let CueKind::Group(g) = &cue.kind {
                    groups(&g.cues, out);
                    out.push((cue.id, cue.descendants()));
                }
            }
        }
        if stopped.is_empty() {
            return;
        }
        let mut all = Vec::new();
        groups(self.show.roots(), &mut all);
        let plays_on = |a: &Active| !a.stopping || a.continues;
        for (group, inside) in all {
            if !inside.iter().any(|id| stopped.contains(id)) || by.is_some_and(|by| inside.contains(&by)) {
                continue;
            }
            let goes_on = self.active.iter().any(|a| inside.contains(&a.cue) && plays_on(a))
                || self.timers.iter().any(|t| inside.contains(&t.cue))
                || self.group_follows.iter().any(|f| inside.contains(&f.group))
                // A fade ends with the voices it moves.
                || self.fading.iter().any(|f| {
                    let moved = |m: &Move| self.active.iter().any(|a| a.voice == m.voice && plays_on(a));
                    inside.contains(&f.cue) && f.goes_on(&self.faders, moved)
                });
            if !goes_on {
                self.group_follows.retain(|f| f.group != group);
                self.timers.retain(|t| t.kind != TimerKind::Follow || t.owner != group);
            }
        }
    }

    /// Stops the hit cues at once (with the short stop blend), and what they
    /// would still start; all: like STOP ALL. `by`: the cue that does it.
    fn stop_hit(&mut self, hit: &Hit, by: Option<CueId>) {
        if let Hit::All = hit {
            self.stop_all();
            return;
        }
        let stopped = self.still_going(hit);
        self.stop_pending(hit);
        let voices: Vec<VoiceId> = self
            .active
            .iter_mut()
            .filter(|a| hit.hits(a.cue, &a.busses))
            .map(|a| {
                (a.stopping, a.fade_left) = (true, None);
                cancel_follow(a)
            })
            .collect();
        self.end_chains(&voices);
        self.end_group_chains(&stopped, by);
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.stop(v));
        }
        self.end_cut_ducks(by, &stopped);
    }

    /// Starts the chosen cues as part of GO `go` (a sound cue from `from`,
    /// seconds in the file), without moving the playhead; paused ones go
    /// on. A running cue is no second trigger: it plays on, with a warning.
    fn start_hit(&mut self, cue: &Cue, hit: &Hit, from: Option<StartFrom>, now: Instant, go: u64) {
        let Hit::Cues { targets, .. } = hit else { return };
        for &target in targets {
            if self.endless == Some((go, now)) {
                return;
            }
            if !self.is_running_tree(target) {
                // Like one that starts it by hand: nothing of it, nor of its chain.
                if let Some(cue) = self.show.cue(target).filter(|cue| cue.disarmed) {
                    self.notices.push(Notice::Disarmed { cue: CueName::of(cue) });
                    continue;
                }
                // A start cue starting itself (or one that starts it) would never end.
                if self.goto_depth >= GOTO_DEPTH {
                    self.endless = Some((go, now));
                    self.notices.push(Notice::StartLoop { cue: CueName::of(cue) });
                    return;
                }
                self.goto_depth += 1;
                self.trigger_from(target, now, false, go, from);
                self.goto_depth -= 1;
                continue;
            }
            let ids = self.with_descendants(target);
            if self.is_paused(&ids) && !self.is_playing(Some(&ids)) {
                self.set_paused(Some(&ids), false, now);
            } else if let Some(cue) = self.show.cue(target) {
                self.notices.push(Notice::AlreadyRunning { cue: CueName::of(cue) });
            }
        }
    }

    /// True if anything of the cues `ids` is paused.
    fn is_paused(&self, ids: &[CueId]) -> bool {
        self.active.iter().any(|a| ids.contains(&a.cue) && a.paused_at.is_some())
            || self.timers.iter().any(|t| ids.contains(&t.owner) && t.paused.is_some())
            || self.fading.iter().any(|f| ids.contains(&f.cue) && f.paused_at.is_some())
    }

    fn pause_hit(&mut self, hit: &Hit, action: PauseAction, now: Instant) {
        let ids: Option<Vec<CueId>> = match hit {
            Hit::All => None,
            Hit::Cues { ids, .. } => Some(ids.clone()),
            Hit::Bus(_) => {
                let mut ids = self.hit_cues(hit);
                // Playlists waiting in a gap that go to the bus too.
                let show = &self.show;
                ids.extend(self.timers.iter().filter_map(|t| match show.cue(t.cue).map(|c| &c.kind) {
                    Some(CueKind::Playlist(p)) if hit.hits(t.cue, &show.heard_sends(&p.busses)) => {
                        Some(t.cue)
                    }
                    _ => None,
                }));
                Some(ids)
            }
        };
        let pause = match action {
            PauseAction::Pause => true,
            PauseAction::Resume => false,
            PauseAction::Toggle => self.is_playing(ids.as_deref()),
        };
        self.set_paused(ids.as_deref(), pause, now);
    }

    /// Applies a volume cue (a step is added to each target's current level,
    /// between the show's limits) and returns how long it takes and what it fades of which voices.
    /// No running target counts as success. `by`: the cue that does it. `late`: it was due so long ago (see
    /// [`Runner::replay_on_live`]); its fades are shorter by that.
    fn apply_volume(
        &mut self,
        hit: &Hit,
        f: &VolumeCue,
        by: Option<CueId>,
        now: Instant,
        late: Duration,
    ) -> (Duration, Vec<(VoiceId, Held)>) {
        let mut longest = Duration::ZERO;
        let stop = f.action == VolumeAction::FadeOut;
        let stopped = if stop { self.still_going(hit) } else { Vec::new() };
        // Before the voices are marked as stopping: it ends the moves of the
        // hit cues, also those to a stop.
        if stop {
            self.stop_pending(hit);
        }
        if !stop {
            let by = f.action == VolumeAction::FadeBy;
            self.warn_stopping(hit, if by { FadingIgnores::FadeByStep } else { FadingIgnores::FadeToLevel });
        }
        let show = &self.show;
        let targets: Vec<(VoiceId, f64, f64, f64, f64, bool)> = self
            .active
            .iter_mut()
            // "Fade to" would undo a fade to a stop.
            .filter(|a| hit.hits(a.cue, &a.busses) && (stop || !a.stopping))
            // "Fade to" leaves the cue running, so what follows it stays.
            .map(|a| {
                let current = a.level.unwrap_or_else(|| own_volume(show, a));
                a.stopping |= stop;
                (
                    if stop { cancel_follow(a) } else { a.voice },
                    a.fade_out,
                    envelope_trim_db(a),
                    a.normalize_db,
                    current,
                    a.paused_at.is_some(),
                )
            })
            .collect();
        let voices: Vec<VoiceId> = targets.iter().map(|(voice, ..)| *voice).collect();
        if stop {
            self.end_chains(&voices);
            self.end_group_chains(&stopped, by);
        }
        let c = self.curve(&f.curve);
        let mut moved = Vec::new();
        for (voice, own_fade, trim_db, normalize_db, current, paused) in targets {
            let d = secs(f.duration.unwrap_or(own_fade)).saturating_sub(late);
            let slots = self.fade_sends(voice, f, d, c);
            // The engine applies a fade to a paused voice at once.
            if !paused && (f.fades_level() || !slots.is_empty()) {
                longest = longest.max(d);
            }
            moved.extend(slots.into_iter().map(|slot| (voice, Held::Send(slot))));
            if !f.fades_level() {
                continue;
            }
            self.take_over(voice, Held::Gain);
            moved.push((voice, Held::Gain));
            match f.action {
                VolumeAction::FadeTo | VolumeAction::FadeBy => {
                    let volume = if f.action == VolumeAction::FadeBy {
                        // From silence, a step up starts at the minimum; below it
                        // nothing is counted that steps up would have to undo.
                        let min = self.show.level_limits.min_db;
                        (current.max(min) + f.volume_db.unwrap_or(0.0)).max(min)
                    } else {
                        f.volume_db.unwrap_or(f64::NEG_INFINITY)
                    };
                    let volume = volume.min(self.show.level_limits.max_db);
                    let gain = level_gain(&self.show.level_limits, volume, normalize_db, trim_db);
                    if let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) {
                        a.level = Some(volume);
                    }
                    self.send(|e| e.ramp(voice, gain, d, c, false));
                }
                VolumeAction::FadeOut => {
                    if let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) {
                        a.fade_to_stop(d, now);
                    }
                    self.send(|e| e.fade_out(voice, d, c));
                }
            }
        }
        self.end_cut_ducks(by, &[]);
        (longest, moved)
    }

    /// Fades the sends volume cue `f` names over `d`, those voice `voice` goes to; a step of 0 leaves one as it is
    /// going. Returns the slots of those that move.
    fn fade_sends(&mut self, voice: VoiceId, f: &VolumeCue, d: Duration, curve: Curve) -> Vec<usize> {
        let (least, most) = f.send_range().into_inner();
        let min = self.show.level_limits.min_db;
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return Vec::new() };
        let mut moves = Vec::new();
        for send in f.faded_sends() {
            // (A deleted cue may still go to a bus that is gone too.)
            let own = a.busses.iter().find(|own| own.bus == send.bus && self.show.bus(&own.bus).is_some());
            let Some(own) = own.cloned() else { continue };
            let mut level_db = send.level_db.clamp(least, most);
            if f.action == VolumeAction::FadeBy {
                if level_db == 0.0 {
                    continue;
                }
                let going = a.live_send(&own.bus).map_or(own.level_db, |live| live.level_db);
                level_db = send_step(going, level_db, min);
            }
            let gain = send_gain(level_db);
            // One without a slot is silent, and gets this gain with its slot.
            moves.extend(self.slots.slot_of(&own.bus).map(|slot| (slot, gain)));
            a.set_live_send(LiveSend { own, level_db, gain });
        }
        for &(slot, gain) in &moves {
            self.move_send(voice, slot, gain, d, curve);
        }
        moves.into_iter().map(|(slot, _)| slot).collect()
    }

    /// Warns about chosen targets fading out to a stop, which the action leaves
    /// alone (it would undo the stop); like starting a running cue. Targets
    /// "all" and a bus take such cues in by nature and stay quiet.
    fn warn_stopping(&mut self, hit: &Hit, ignores: FadingIgnores) {
        let Hit::Cues { ids, .. } = hit else { return };
        let mut fading: Vec<CueId> = Vec::new();
        for a in self.active.iter().filter(|a| a.stopping && ids.contains(&a.cue)) {
            if !fading.contains(&a.cue) {
                fading.push(a.cue);
            }
        }
        for id in fading {
            if let Some(cue) = self.show.cue(id) {
                self.notices.push(Notice::FadingNoEffect { cue: CueName::of(cue), ignores });
            }
        }
    }

    /// Moves the balance of the hit cues to `pan` over `d`; returns the
    /// voices it moves.
    fn apply_pan(
        &mut self,
        hit: &Hit,
        pan: f64,
        relative: bool,
        d: Duration,
        curve: &FadeCurve,
    ) -> Vec<VoiceId> {
        let pan = if pan.is_nan() { 0.0 } else { pan };
        let moves: Vec<(VoiceId, f64)> = self
            .active
            .iter_mut()
            .filter(|a| hit.hits(a.cue, &a.busses))
            .map(|a| {
                let to = if relative { a.pan_set.unwrap_or(a.pan) + pan } else { pan };
                let to = to.clamp(-1.0, 1.0);
                // Steps from the item's own pan carry over as steps; a value set (a cue's) as that value.
                a.pan_offset = relative && (a.pan_set.is_none() || a.pan_offset);
                a.pan_set = Some(to);
                (a.voice, to)
            })
            .collect();
        let curve = Curve::amplitude(engine_shape(&curve.shape));
        // A jump would click.
        let d = d.max(PARAM_SMOOTHING);
        for &(v, to) in &moves {
            self.take_over(v, Held::Pan);
            self.send(|e| e.pan_to(v, to as f32, d, curve));
        }
        moves.into_iter().map(|(v, _)| v).collect()
    }

    /// Moves rate and transposition of the hit cues (each `None` part stays;
    /// with `relative` both are added to each cue's current ones) over
    /// `d`; whether the pitch follows the rate is each cue's own setting.
    /// Returns the voices it moves. A live cue has neither.
    fn apply_rate(
        &mut self,
        hit: &Hit,
        set: SpeedSet,
        relative: bool,
        d: Duration,
        curve: &FadeCurve,
    ) -> Vec<VoiceId> {
        let set = SpeedSet {
            rate: set.rate.filter(|r| !r.is_nan()),
            transpose: set.transpose.filter(|t| !t.is_nan()),
        };
        let moves: Vec<(VoiceId, f32, f32)> = self
            .active
            .iter_mut()
            .filter(|a| a.plays_file() && hit.hits(a.cue, &a.busses))
            .map(|a| {
                let current = a.speed_set.over(a.speed).clamped();
                let rate = set.rate.map(|r| if relative { current.rate + r } else { r });
                // A step stays in the range, so nothing beyond it is counted that steps back would have to undo.
                let transpose = set.transpose.map(|t| match relative {
                    true => (current.transpose + t).clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX),
                    false => t,
                });
                if rate.is_some() {
                    a.rate_offset = relative && (a.speed_set.rate.is_none() || a.rate_offset);
                }
                a.speed_set = SpeedSet {
                    rate: rate.map(|r| r.clamp(RATE_MIN, RATE_MAX)).or(a.speed_set.rate),
                    transpose: transpose.or(a.speed_set.transpose),
                };
                a.speed_moved = true;
                let (rate, pitch) = a.speed_set.over(a.speed).factors();
                (a.voice, rate as f32, pitch as f32)
            })
            .collect();
        let curve = Curve::amplitude(engine_shape(&curve.shape));
        // A jump would click.
        let d = d.max(PARAM_SMOOTHING);
        for &(v, rate, pitch) in &moves {
            self.take_over(v, Held::Speed);
            self.send(|e| e.speed_to(v, rate, pitch, d, curve));
        }
        moves.into_iter().map(|(v, ..)| v).collect()
    }

    /// Brings the level and pan of the hit cues, and what was moved of their
    /// speed and sends, back to their cues' own over `d`; cues fading out to a stop are left alone. Returns the
    /// voices it moves.
    fn apply_reset(&mut self, hit: &Hit, d: Duration) -> Vec<(VoiceId, Held)> {
        self.warn_stopping(hit, FadingIgnores::Reset);
        let show = &self.show;
        /// Where a voice goes back to: gain, pan, rate and pitch if a rate
        /// cue moved them, and the sends (by slot) volume cues moved.
        type Back = (VoiceId, f32, f32, Option<(f32, f32)>, Vec<(usize, f32)>);
        let (slots, now) = (&self.slots, self.clock());
        let targets: Vec<Back> = self
            .active
            .iter_mut()
            .filter(|a| !a.stopping && hit.hits(a.cue, &a.busses))
            .map(|a| {
                a.level = None;
                (a.pan_set, a.pan_offset, a.rate_offset) = (None, false, false);
                let pan = own_pan(show, a);
                let gain = own_gain(a);
                // Rate and transposition back to the cue's own, if a rate cue moved them.
                let speed = (a.speed_set != SpeedSet::default()).then(|| {
                    a.speed_set = SpeedSet::default();
                    let (rate, pitch) = a.speed.factors();
                    (rate as f32, pitch as f32)
                });
                let sends = (a.busses.iter())
                    .filter_map(|own| Some((slots.slot_of(&own.bus)?, own)))
                    .filter(|(slot, own)| {
                        // Also one on its way back already.
                        let moves = a.send_ends(*slot) || !a.send_left(*slot, now).is_zero();
                        moves || a.live_send(&own.bus).is_some()
                    })
                    .map(|(slot, own)| (slot, send_gain(own.level_db)))
                    .collect();
                a.live_sends.clear();
                (a.voice, gain, pan.clamp(-1.0, 1.0) as f32, speed, sends)
            })
            .collect();
        let d = d.max(PARAM_SMOOTHING);
        let c = self.smooth();
        let mut moved = Vec::new();
        for (v, gain, pan, speed, sends) in targets {
            self.take_over(v, Held::Gain);
            self.take_over(v, Held::Pan);
            self.send(|e| e.ramp(v, gain, d, c, false));
            self.send(|e| e.pan_to(v, pan, d, Curve::S));
            moved.extend([(v, Held::Gain), (v, Held::Pan)]);
            if let Some((rate, pitch)) = speed {
                self.take_over(v, Held::Speed);
                self.send(|e| e.speed_to(v, rate, pitch, d, Curve::S));
                moved.push((v, Held::Speed));
            }
            for (slot, gain) in sends {
                self.move_send(v, slot, gain, d, c);
                moved.push((v, Held::Send(slot)));
            }
        }
        moved
    }

    /// Jumps within the hit cues' voices; a playlist only relative, within
    /// its current item.
    fn apply_position(&mut self, hit: &Hit, to: PositionTo, crossfade: u32, now: Instant) {
        let rate = self.engine.config().sample_rate as f64;
        let mut seeks = Vec::new();
        let mut missing = Vec::new();
        for a in self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)) {
            match position_target(&self.show, a, to, rate) {
                Some(Some(t)) => seeks.push((a.voice, t)),
                Some(None) => missing.push(a.cue),
                None => {}
            }
        }
        for cue in missing {
            if let Some(c) = self.show.cue(cue) {
                self.notices.push(Notice::MarkMissing { cue: CueName::of(c) });
            }
        }
        self.seek_voices(&seeks, now, crossfade);
    }

    /// Moves a running cue to the frame `to` returns (given `by` seconds in
    /// frames). Of a live cue only the time elapsed moves, and only if it has a duration.
    fn jump(&mut self, id: CueId, now: Instant, by: f64, to: impl Fn(&Active, usize) -> usize) {
        let rate = self.engine.config().sample_rate as f64;
        let step = (by.clamp(0.0, MAX_SECS) * rate).round() as usize;
        let ids = self.with_descendants(id);
        let hit = self.active.iter().filter(|a| ids.contains(&a.cue) && !a.is_endless());
        let seeks: Vec<(VoiceId, usize)> = hit.map(|a| (a.voice, to(a, step))).collect();
        let crossfade = self.engine.frames(JUMP_CROSSFADE);
        self.seek_voices(&seeks, now, crossfade);
    }

    /// Moves voices to frames; vamps jumped over count as left, and a
    /// jump back before vamps left already holds there again (as does a
    /// counted loop left early).
    fn seek_voices(&mut self, seeks: &[(VoiceId, usize)], now: Instant, crossfade: u32) {
        let rate = self.engine.config().sample_rate as f64;
        let mut sends = Vec::new();
        for &(voice, to) in seeks {
            let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { continue };
            let target = to.min(a.end_frame);
            // Elapsed time follows the jump (in real time at the cue's rate).
            let delta = (target as f64 - a.frame as f64) / rate / (a.rate_now as f64).max(0.01);
            if let Some(started) = a.started {
                a.started = Some(if delta >= 0.0 {
                    started.checked_sub(secs(delta)).unwrap_or(started)
                } else {
                    (started + secs(-delta)).min(a.paused_at.unwrap_or(now))
                });
            }
            let back = target < a.frame;
            let passed = a.loops.iter().filter(|l| l.repeats.is_none() && l.end <= target).count();
            a.exits = if back { passed } else { a.exits.max(passed) };
            // A counted loop left early holds again for the passes it had
            // left (the engine keeps its pass).
            a.cut_short &= !back;
            (a.frame, a.frame_at) = (target, Some(now));
            sends.push((a.voice, target, back));
        }
        for (v, frame, back) in sends {
            self.send(
                |e| if back { e.seek_rearming(v, frame, crossfade) } else { e.seek(v, frame, crossfade) },
            );
        }
    }

    /// Sends all messages of an OSC cue; stops at the first failure.
    fn send_osc(&self, cue: &jq_show::OscCue) -> Result<(), Detail> {
        let device = cue.device.as_deref().ok_or(Detail::RunnerNoOscDevice)?;
        if !self.settings.osc_hosts.contains_key(device)
            && let Some(unset) =
                self.show.devices.iter().find(|known| known.id == device && known.host.trim().is_empty())
        {
            // Added by a library preset; the operator has yet to set it.
            return Err(Detail::RunnerOscNoAddress { device: unset.name.clone() });
        }
        let target = osc::device_target(&self.show, &self.settings, device)
            .ok_or_else(|| Detail::RunnerOscDeviceMissing { device: device.to_owned() })?;
        let out = self.osc_out.as_ref().ok_or(Detail::RunnerOscUnavailable)?;
        for message in &cue.messages {
            out.send(&target, &osc::encode(message)?)?;
        }
        Ok(())
    }

    /// Hands all messages of MIDI cue `name` to the output, up to the first
    /// one with a value out of range.
    fn send_midi(&mut self, name: &CueName, cue: &jq_show::MidiCue) -> Result<(), Detail> {
        let out = self.midi_out.as_mut().ok_or(Detail::RunnerNoMidiOutput)?;
        let mut messages = Vec::with_capacity(cue.messages.len());
        let mut bad = None;
        for message in &cue.messages {
            match midi::encode(message) {
                Ok(bytes) => messages.push(bytes),
                Err(e) => {
                    bad = Some(e);
                    break;
                }
            }
        }
        if !messages.is_empty() {
            out.send(name, messages)?;
        }
        bad.map_or(Ok(()), Err)
    }

    /// Plays a sound cue on the preview output from `at` seconds (cue time)
    /// to `until` (default: the cue's end), at the cue's level, to find
    /// positions in it (waveform editor). A preview of the same cue already
    /// playing this way to the same end moves there instead. Never touches
    /// the show.
    pub fn preview_at(&mut self, id: CueId, at: f64, until: Option<f64>) {
        self.preview_from(id, None, at, until);
    }

    /// Like [`Runner::preview_at`], but plays `draft` (the cue as an editor
    /// has it before applying it: its parts, start, end, level, …) in
    /// place of the show's version of sound cue `id`; `at` and `until` count
    /// in the draft's cue time.
    pub fn preview_draft(&mut self, id: CueId, draft: SoundCue, at: f64, until: Option<f64>) {
        self.preview_from(id, Some(Box::new(draft)), at, until);
    }

    fn preview_from(&mut self, id: CueId, draft: Option<Box<SoundCue>>, at: f64, until: Option<f64>) {
        let frame = self.frame_at(at);
        let until = until.map(|secs| self.frame_at(secs));
        if let Some(p) = self.preview.as_ref().filter(|p| {
            p.cue == id
                && p.from.is_some()
                && p.until == until
                && p.draft == draft
                && p.loop_point.is_none()
                && p.voice.is_some()
        }) && let Some(sound) = self.previewed(p.cue, p.draft.as_deref())
            // Its fade-in is the cue's from its start on: moved across that, it starts anew.
            && p.fades_in == (sound.fade_in > 0.0 && frame >= self.frame_at(sound.start))
            && let Some(buffer) = self.cache.buffer(&p.path)
            && self.sound_places(sound, &p.path, frame).into_iter().all(|f| ready_at(buffer, f))
        {
            let voice = p.voice;
            if let Some(p) = self.preview.as_mut() {
                (p.from, p.start_frame, p.frame) = (Some(frame), frame, frame);
            }
            let crossfade = self.engine.frames(JUMP_CROSSFADE);
            let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
            if let Some(voice) = voice
                && let Err(e) = engine.seek(voice, frame, crossfade)
            {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
            }
            return;
        }
        self.stop_preview();
        self.start_preview(id, draft, Some(frame), until, None);
    }

    /// Plays the loop point of `vamp` in `draft` (sound cue `id` as an editor
    /// has it, see [`Runner::preview_draft`]): `lead` seconds (cue time) up
    /// to the vamp's end, the jump back to its start as the show makes it,
    /// and `lead` seconds from there; then it stops by itself.
    pub fn preview_vamp(&mut self, id: CueId, draft: SoundCue, vamp: Vamp, lead: f64) {
        let lead = lead.clamp(0.0, MAX_SECS);
        let (start, end) = (self.frame_at(vamp.start), self.frame_at(vamp.end));
        let from = self.frame_at((vamp.end - lead).max(vamp.start));
        self.stop_preview();
        let point = LoopPoint { start, end, lead };
        self.start_preview(id, Some(Box::new(draft)), Some(from), None, Some(point));
    }

    /// The sound cue a preview of cue `id` plays: `draft`, or the show's.
    fn previewed<'a>(&'a self, id: CueId, draft: Option<&'a SoundCue>) -> Option<&'a SoundCue> {
        match (draft, self.show.cue(id).map(|c| &c.kind)) {
            (Some(draft), _) => Some(draft),
            (None, Some(CueKind::Sound(s))) => Some(s),
            _ => None,
        }
    }

    /// How sound cue `id` is heard in a preview (see [`PreviewSound`]);
    /// an error for another kind of cue or a placeholder.
    pub fn preview_sound(&self, id: CueId) -> Result<PreviewSound, NoPreview> {
        let Some(CueKind::Sound(s)) = self.show.cue(id).map(|c| &c.kind) else {
            return Err(NoPreview::NotSound);
        };
        self.sound_preview(s)
    }

    fn sound_preview(&self, s: &SoundCue) -> Result<PreviewSound, NoPreview> {
        if s.is_placeholder() {
            return Err(NoPreview::Placeholder);
        }
        Ok(self.preview_of(s))
    }

    /// How `s` is heard, whatever it plays.
    fn preview_of(&self, s: &SoundCue) -> PreviewSound {
        let (rate, pitch) = s.speed.factors();
        PreviewSound {
            path: jq_show::paths::resolve(&self.media_dir, &s.file),
            arranged: s.has_parts().then(|| Arc::new(s.clone())),
            start: s.start,
            end: s.end,
            gain: db_to_gain(self.level_db(s.volume_db, normalize_of(s)) as f32),
            pan: s.pan.clamp(-1.0, 1.0) as f32,
            rate: rate as f32,
            pitch: pitch as f32,
            fade_in: s.fade_in.max(0.0),
            end_fade: if s.end_fade { s.fade_out.max(0.0) } else { 0.0 },
            fade_in_curve: self.curve(&s.curves.fade_in),
            end_fade_curve: self.curve(&s.curves.fade_out),
        }
    }

    /// Queues a sound cue (or `draft` of it) for preview (from cue frame
    /// `from` to `until` or the file's end, or else its start–end; looping
    /// in `loop_point` to the cue's end); it starts once its file is loaded,
    /// so the show thread never waits for the disk.
    fn start_preview(
        &mut self,
        id: CueId,
        draft: Option<Box<SoundCue>>,
        from: Option<usize>,
        until: Option<usize>,
        loop_point: Option<LoopPoint>,
    ) {
        if draft.is_none()
            && let Some(CueKind::Live(live)) = self.show.cue(id).map(|cue| &cue.kind)
        {
            let live = live.clone();
            return self.start_live_preview(id, &live);
        }
        let Some(s) = self.previewed(id, draft.as_deref()) else { return };
        if s.is_placeholder() {
            self.notices.push(Notice::PreviewPlaceholder);
            return;
        }
        if !self.settings.preview_enabled() {
            self.notices.push(Notice::NoPreviewOutput);
            return;
        }
        let path = jq_show::paths::resolve(&self.media_dir, &s.file);
        let start = from.unwrap_or_else(|| self.frame_at(s.start));
        let mut places = self.sound_places(s, &path, start);
        if let Some(point) = loop_point {
            // Where it jumps back to.
            places.extend(self.sound_places(s, &path, point.start));
        }
        if self.cache.buffer(&path).is_none() {
            self.cache.request(&path, Hold::Whole, 0);
        }
        self.preview = Some(Preview {
            cue: id,
            draft,
            path,
            input: None,
            places,
            voice: None,
            fades_in: false,
            from,
            until,
            loop_point,
            stops_after: None,
            start_frame: start,
            end_frame: 0,
            frame: start,
            frame_at: None,
            rate: 1.0,
            started: None,
        });
        self.hint_streams();
        self.start_preview_when_loaded();
    }

    /// Plays a live cue on the preview output, from its start and with its fades, for as long as it lasts. With a
    /// preview engine of its own its input has to be connected there first and joins in then.
    fn start_live_preview(&mut self, id: CueId, live: &LiveCue) {
        if !self.settings.preview_enabled() {
            self.notices.push(Notice::NoPreviewOutput);
            return;
        }
        let s = inputs::as_sound(live);
        self.preview = Some(Preview {
            cue: id,
            draft: None,
            path: PathBuf::new(),
            input: Some(live.input.clone()),
            places: Vec::new(),
            voice: None,
            fades_in: false,
            from: None,
            until: None,
            loop_point: None,
            stops_after: None,
            start_frame: 0,
            end_frame: 0,
            frame: 0,
            frame_at: None,
            rate: 1.0,
            started: None,
        });
        self.sync_inputs();
        let sound = self.preview_of(&s);
        let channel = self.settings.preview_first_channel();
        let trim = self.preview_gain();
        let of = if self.preview_engine.is_some() { InputEngine::Preview } else { InputEngine::Main };
        let slot = self.inputs.slot(&live.input, of);
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        let rate = engine.config().sample_rate;
        let buffer = Arc::new(AudioBuffer::live(rate, slot, AudioBuffer::ENDLESS));
        let length = |secs: f64| (secs.clamp(0.0, MAX_SECS) * f64::from(rate)).round() as usize;
        let end = sound.end.map_or(buffer.frames(), length);
        let mut params = sound.voice(buffer, 0, end, channel, |d| engine.frames(d));
        params.trim = trim;
        match engine.play(params) {
            Ok(voice) => {
                if let Some(p) = self.preview.as_mut() {
                    (p.voice, p.end_frame) = (Some(voice), end);
                }
                self.tell_dry_preview(id, &live.input);
            }
            Err(e) => {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
                self.preview = None;
            }
        }
    }

    fn tell_dry_preview(&mut self, id: CueId, input: &str) {
        let settings = &self.settings.input_routing;
        let problem = (self.inputs.problem(&self.show, input, settings))
            .or_else(|| self.inputs.heard_problem(input, settings));
        if let (Some(why), Some(cue)) = (problem, self.show.cue(id)) {
            let (cue, input) = (CueName::of(cue), self.show.input_name(input).to_owned());
            self.notices.push(Notice::LiveSilent { cue, others: 0, input, why });
        }
    }

    fn start_preview_when_loaded(&mut self) {
        let Some(p) = self.preview.as_ref().filter(|p| p.voice.is_none() && p.input.is_none()) else {
            return;
        };
        if let Some(e) = self.cache.settled_error(&p.path) {
            self.notices.push(Notice::PreviewNotLoadable { error: e.clone() });
            self.preview = None;
            return;
        }
        // A streamed file also needs the parts played first, or it would
        // start with silence.
        if !self.cache.buffer(&p.path).is_some_and(|b| p.places.iter().all(|&f| ready_at(b, f))) {
            return;
        }
        let sound = match p.draft.as_deref() {
            Some(draft) => self.sound_preview(draft),
            None => self.preview_sound(p.cue),
        };
        let (Ok(sound), Ok((file, _))) = (sound, self.cache.get_now(&p.path.clone())) else {
            self.preview = None;
            return;
        };
        let buffer = sound.buffer(file);
        let rate = self.engine.config().sample_rate as f64;
        let frames = |secs: f64| (secs.clamp(0.0, MAX_SECS) * rate).round() as usize;
        let start = p.start_frame.min(buffer.frames());
        let cue_end = sound.end.map_or(buffer.frames(), frames).min(buffer.frames()).max(start);
        let end = match p.from {
            Some(_) if p.loop_point.is_none() => {
                p.until.map_or(buffer.frames(), |until| until.min(buffer.frames())).max(start)
            }
            _ => cue_end,
        };
        // The vamp as the show loops it (inside the cue's end), with it how long the preview lasts.
        let looped = p
            .loop_point
            .map(|point| (point, point.end.min(cue_end)))
            .filter(|&(point, end)| point.start < end && start < end);
        let stops_after = looped.map(|(point, loop_end)| {
            ((loop_end - start) as f64 / rate + point.lead) / f64::from(sound.rate.max(0.01))
        });
        let channel = self.settings.preview_first_channel();
        let trim = self.preview_gain();
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        let fades_in = sound.fades_in(start, f64::from(buffer.sample_rate()));
        let mut params = sound.voice(buffer, start, end, channel, |d| engine.frames(d));
        params.trim = trim;
        if let Some((point, loop_end)) = looped {
            params.loops =
                Arc::from([LoopRegion { start: point.start, end: loop_end, repeats: None, delay: 0 }]);
            params.loop_crossfade_frames = engine.frames(LOOP_CROSSFADE);
        }
        match engine.play(params) {
            Ok(voice) => {
                if let Some(p) = self.preview.as_mut() {
                    (p.voice, p.start_frame, p.end_frame, p.frame) = (Some(voice), start, end, start);
                    (p.stops_after, p.fades_in) = (stops_after, fades_in);
                }
            }
            Err(e) => {
                self.notices.push(Notice::PreviewFailed { error: e.detail() });
                self.preview = None;
            }
        }
    }

    /// Moves a playing preview to the level of the preview output; one still
    /// loading starts at it.
    fn trim_preview(&mut self) {
        let Some(voice) = self.preview.as_ref().and_then(|p| p.voice) else { return };
        let gain = self.preview_gain();
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        if let Err(e) = engine.set_trim(voice, gain) {
            self.notices.push(Notice::PreviewFailed { error: e.detail() });
        }
    }

    /// Follows the preview voice's events (from either engine).
    fn preview_event(&mut self, event: &Event, now: Instant) {
        let sample_rate = self.preview_engine.as_ref().unwrap_or(&self.engine).config().sample_rate as f64;
        let Some(p) = self.preview.as_mut() else { return };
        match *event {
            Event::Started(id) if Some(id) == p.voice => p.started = Some(now),
            Event::Position { id, frame, rate, .. } if Some(id) == p.voice => {
                let per_sec = sample_rate * (rate as f64).max(0.01);
                let expected = p.frame as f64 + carried_on(p.frame_at, now) * per_sec;
                let at = reported_at(Some(expected), frame, per_sec, now);
                (p.frame, p.rate, p.frame_at) = (frame, rate, Some(at));
            }
            Event::Finished { id, .. } | Event::Rejected { id, .. } if Some(id) == p.voice => {
                self.preview = None
            }
            _ => {}
        }
    }

    /// Stops a preview of a loop point that has played it.
    fn end_loop_preview(&mut self, now: Instant) {
        let done = self.preview.as_ref().is_some_and(|p| match (p.started, p.stops_after) {
            (Some(started), Some(after)) => now.saturating_duration_since(started).as_secs_f64() >= after,
            _ => false,
        });
        if done {
            self.stop_preview();
        }
    }

    fn stop_preview(&mut self) {
        let Some(voice) = self.preview.take().and_then(|p| p.voice) else { return };
        let engine = self.preview_engine.as_mut().unwrap_or(&mut self.engine);
        if let Err(e) = engine.stop(voice) {
            self.notices.push(Notice::PreviewFailed { error: e.detail() });
        }
    }

    /// Leaves the innermost loop or vamp (or all of them) of the running
    /// cues `ids`: the next vamp not yet released, an endless loop, or a
    /// counted loop with passes left (it ends after the pass it is on; on
    /// its last pass there is nothing to leave). None running counts as
    /// success. Exit-loop cues and second triggers share it. Returns the
    /// voices that leave a loop.
    fn exit_loops(&mut self, ids: &[CueId], exit: ExitLoop) -> Vec<VoiceId> {
        let (all, stop) = (exit.level == LoopLevel::All, exit.stop);
        let exit = match exit.mode {
            ExitMode::LoopEnd => LoopExit::AtLoopEnd,
            ExitMode::NextMark => {
                LoopExit::AtNextMark { crossfade_frames: self.engine.frames(LOOP_CROSSFADE) }
            }
            ExitMode::Immediate => {
                LoopExit::Immediate { crossfade_frames: self.engine.frames(EXIT_CROSSFADE) }
            }
        };
        let voices: Vec<VoiceId> = self
            .active
            .iter_mut()
            .filter(|a| ids.contains(&a.cue) && (a.exits < a.open_loops || a.counted_left()))
            .map(|a| {
                if a.exits < a.open_loops {
                    a.exits = if all { a.open_loops } else { a.exits + 1 };
                } else {
                    a.cut_short = true;
                }
                a.voice
            })
            .collect();
        for &v in &voices {
            self.send(|e| e.exit_loop(v, exit, all, stop));
        }
        voices
    }

    /// Fades one cue out and stops it, over `time` seconds or else its own fade-out time (FADE ALL time if 0), along
    /// the curve of FADE ALL.
    fn fade_cue(&mut self, id: CueId, time: Option<f64>, now: Instant) {
        let hit = self.cue_hit(id);
        let ids = self.hit_cues(&hit);
        let stopped = self.still_going(&hit);
        // Its post-wait ends with it: the operator broke off the chain.
        self.drop_pending(&ids);
        let fade_all = self.settings.fade_all;
        // Voices already on their way out keep their fade: starting
        // it anew from the current level would only drag it out.
        let running = self.active.iter().any(|a| ids.contains(&a.cue));
        // A playlist on its way to its next item ends with that fade instead.
        let mut ended = false;
        for a in self.active.iter_mut().filter(|a| ids.contains(&a.cue) && a.stopping && a.continues) {
            a.end_items();
            ended = true;
        }
        let voices: Vec<_> = self
            .active
            .iter_mut()
            .filter(|a| ids.contains(&a.cue) && !a.stopping)
            .map(|a| {
                let own = if a.fade_out > 0.0 { a.fade_out } else { fade_all };
                let d = secs(time.unwrap_or(own));
                a.fade_to_stop(d, now);
                (cancel_follow(a), d)
            })
            .collect();
        if running
            && voices.is_empty()
            && !ended
            && let Some(cue) = self.show.cue(id)
        {
            self.notices.push(Notice::AlreadyFading { cue: CueName::of(cue) });
        }
        self.end_group_chains(&stopped, None);
        let c = self.curve(&self.settings.fade_all_curve);
        for (v, d) in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, d, c));
        }
    }

    /// The soundboard's open page: the first until another one is opened.
    pub fn page(&self) -> Option<PageId> {
        let open = self.page.filter(|page| self.show.page(*page).is_some());
        open.or(self.show.soundboard.first().map(|page| page.id))
    }

    fn turn_page(&mut self, page: PageId, now: Instant) {
        if self.page() != Some(page) {
            self.page_turned = Some(now);
        }
        self.page = Some(page);
    }

    /// One page on or back; stops at the last and the first.
    fn step_page(&mut self, step: isize, now: Instant) {
        let pages = &self.show.soundboard;
        let open = self.page();
        let Some(index) = pages.iter().position(|page| Some(page.id) == open) else { return };
        let to = index.saturating_add_signed(step).min(pages.len() - 1);
        self.turn_page(pages[to].id, now);
    }

    /// Ends everything at once, with what it would still start.
    fn stop_all(&mut self) {
        self.cancel_all();
        self.send(|e| e.stop_all());
        self.end_ducks_of(|_| true);
    }

    /// Clears pending pre-waits and auto-follows (STOP/FADE ALL). Busses stay where the cues that fade them have
    /// brought them.
    fn cancel_all(&mut self) {
        self.loaded = None;
        self.held_effects = None;
        self.pending_moves.clear();
        self.timers.clear();
        self.end_fadings(|_| true);
        self.group_follows.clear();
        self.active.iter_mut().for_each(|a| {
            cancel_follow(a);
        });
    }

    fn set_playhead(&mut self, index: usize) {
        self.move_playhead(index);
        self.arm();
    }

    /// Without arming; every move (also onto the same cue) starts its
    /// Repeat count anew. A scene marker or disarmed cue passes the playhead
    /// on to the first cue after it.
    fn move_playhead(&mut self, index: usize) {
        self.playhead = self.show.playable_from(index);
        self.repeat_done = 0;
    }

    /// Requests the files of the next sound cues and, within the memory limit, of the cues that can be started directly
    /// ([`Runner::standing_by`]); drops buffers no longer needed.
    fn arm(&mut self) {
        if self.firing > 0 || self.forward.is_some() {
            return;
        }
        let show = &self.show;
        // A running playlist's step `from` and, past items whose file failed
        // to load (missing, no audio), the next one after them: that is the
        // one that plays.
        let (cache, orders) = (&self.cache, &self.orders);
        let items_from = |id: CueId, from: usize| {
            let count = show.cue(id).map_or(0, |c| c.media_files().len());
            let mut out = Vec::new();
            for step in from..from + count {
                let Some((path, places)) =
                    step_file(orders.get(&id), step, count).and_then(|index| self.file_of(id, index))
                else {
                    break;
                };
                let failed = cache.error(&path).is_some();
                out.extend(places.into_iter().map(|place| (path.clone(), place)));
                if !failed {
                    break;
                }
            }
            out
        };
        let mut wanted: Vec<(PathBuf, usize)> = Vec::new();
        // Cues whose (first) file is wanted: what the next GOs start.
        let mut cues = ahead(show, self.playhead_cue(), true);
        // Cues still to come from pre-waits, chains and playlists stay armed
        // even though the playhead has moved past them, together with the
        // cues they continue to in turn; a pause frees nothing.
        for t in &self.timers {
            match t.kind {
                TimerKind::Item { step, .. } => wanted.extend(items_from(t.cue, step)),
                TimerKind::Fire { .. } | TimerKind::Follow => cues.extend(ahead(show, Some(t.cue), false)),
            }
        }
        for a in &self.active {
            let waiting = a.follow.map(|next| next.cue).into_iter().chain(a.near_end.map(|(next, _)| next));
            for next in waiting.chain(a.on_exit.iter().map(|e| e.next)) {
                cues.extend(ahead(show, Some(next), false));
            }
            if let Some(item) = a.item {
                wanted.extend(items_from(a.cue, item.step + 1));
            }
        }
        for &GroupFollow { next, .. } in &self.group_follows {
            cues.extend(ahead(show, Some(next.cue), false));
        }
        wanted.extend(self.started_elsewhere(&mut cues));
        let rate = self.engine.config().sample_rate as f64;
        // Where position cues to come move running cues: a far jump in a
        // streamed file lands on a loaded chunk. Only fixed targets (a time,
        // a numbered mark); the others move with playback.
        for id in &cues {
            let Some(CueKind::Position(c)) = self.show.cue(*id).map(|c| &c.kind) else { continue };
            if !matches!(c.to, PositionTo::Absolute { .. } | PositionTo::Mark { .. }) {
                continue;
            }
            let hit = self.hit(*id, &c.targets);
            for a in self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)) {
                if let Some(Some(target)) = position_target(&self.show, a, c.to, rate)
                    && let Some((path, _)) = self.file_of(a.cue, item_file(a))
                {
                    let places = self.cue_places(a.cue, item_file(a), &path, target);
                    wanted.extend(places.into_iter().map(|place| (path.clone(), place)));
                }
            }
        }
        let mut direct = self.standing_by();
        let elsewhere = self.started_elsewhere(&mut direct);
        // Shuffled playlists to come are drawn the order they start in.
        self.drawn.retain(|id, _| cues.contains(id) || direct.contains(id));
        wanted.extend(self.first_files(&cues));
        let mut standby: Vec<Standby> = Vec::new();
        for (path, start) in self.first_files(&direct).into_iter().chain(elsewhere) {
            match standby.iter_mut().find(|file| file.path == path) {
                Some(file) if file.starts.contains(&start) => {}
                Some(file) => file.starts.push(start),
                None => {
                    let length = match self.cache.frames(&path) {
                        Some(frames) => Length::Frames(frames),
                        None if self.cache.error(&path).is_some() => Length::Failed,
                        None => Length::Unknown,
                    };
                    standby.push(Standby { path, starts: vec![start], length });
                }
            }
        }
        let mut starts: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (rank, (path, start)) in wanted.into_iter().enumerate() {
            // In this order, not the map's: the loader thread takes one file
            // after the other, so the next cue's does not wait for later ones.
            if !self.importing.contains(&path) {
                self.cache.request(&path, Hold::Whole, rank);
            }
            let list = starts.entry(path).or_default();
            if !list.contains(&start) {
                list.push(start);
            }
        }
        // The list's next cues come first and do not count towards the limit.
        standby.retain(|file| !starts.contains_key(&file.path) && !self.importing.contains(&file.path));
        let limit = (self.settings.preload_memory_mb as usize) << 20;
        let (plan, state) = preload::plan(&standby, limit, self.cache.streamed_from());
        self.preload = state;
        let first_rank = starts.values().map(Vec::len).sum::<usize>();
        for (file, hold) in standby.into_iter().zip(plan) {
            let Some(hold) = hold else { continue };
            // All the starts before any whole file.
            let rank = first_rank + starts.len() + if hold == Hold::Whole { preload::WHOLE_RANK } else { 0 };
            self.cache.stand_by(&file.path, hold, rank, &file.starts);
            starts.insert(file.path, file.starts);
        }
        let mut keep: HashSet<PathBuf> = starts.keys().cloned().collect();
        if let Some(p) = &self.preview {
            keep.insert(p.path.clone());
        }
        for a in &self.active {
            keep.extend(self.file_of(a.cue, a.item.map_or(0, |item| item.file)).map(|(path, _)| path));
        }
        self.cache.retain(&keep);
        self.starts = starts;
        self.hint_streams();
    }

    /// File `index` of a cue (a sound cue has one, a playlist several), with the frames it starts reading at (more
    /// than one where a sound cue's parts jump within its first seconds).
    fn file_of(&self, id: CueId, index: usize) -> Option<(PathBuf, Vec<usize>)> {
        let cue = self.show.cue(id)?;
        let files = cue.media_files();
        let path =
            files.get(index % files.len().max(1)).map(|f| jq_show::paths::resolve(&self.media_dir, f))?;
        let places = match &cue.kind {
            CueKind::Sound(s) => self.sound_places(s, &path, self.frame_at(s.start)),
            CueKind::Playlist(p) => match p.item(index % p.items.len().max(1)) {
                Some(item) => self.sound_places(&item, &path, self.frame_at(item.start)),
                None => vec![0],
            },
            _ => vec![0],
        };
        Some((path, places))
    }

    /// The cues that can be started at any time, whatever the playhead, each with what it starts in turn. The first are
    /// the last to go when memory is short: those marked to be kept loaded, the buttons of the soundboard's open page,
    /// what has a hotkey or MIDI trigger, the buttons played already (the latest first), all other buttons.
    fn standing_by(&self) -> Vec<CueId> {
        let show = &self.show;
        let open = self.page();
        let buttons = |open_page: bool| {
            let pages = show.soundboard.iter().filter(move |page| (Some(page.id) == open) == open_page);
            pages.flat_map(|page| &page.buttons).filter_map(|button| button.cue_id())
        };
        let kept = show.all().into_iter().filter(|cue| cue.keep_loaded).map(|cue| cue.id);
        let triggered = show.triggers().filter_map(|trigger| trigger.cue()).map(|cue| cue.id);
        let played = self.played.iter().copied().filter(|id| show.cue(*id).is_some());
        let mut seen = HashSet::new();
        kept.chain(buttons(true))
            .chain(triggered)
            .chain(played)
            .chain(buttons(false))
            .flat_map(|id| {
                let mut started = ahead(show, Some(id), false);
                // Where a go-to cue only moves the playhead, the next GO starts.
                if let Some(CueKind::GoTo(goto)) =
                    show.cue(id).filter(|cue| !cue.disarmed).map(|cue| &cue.kind)
                    && !goto.start
                    && let Some(target) = goto.target.filter(|target| show.index_of(*target).is_some())
                {
                    started.extend(ahead(show, Some(target), false));
                }
                started
            })
            .filter(|id| seen.insert(*id))
            .collect()
    }

    /// Adds to `cues` what start cues among them start; returns the files started from a position of the start cue's
    /// instead, with that position.
    fn started_elsewhere(&self, cues: &mut Vec<CueId>) -> Vec<(PathBuf, usize)> {
        let (show, media_dir) = (&self.show, &self.media_dir);
        let rate = self.engine.config().sample_rate as f64;
        let mut wanted = Vec::new();
        // What start cues to come start, from where they start it.
        let starting: Vec<(CueId, Option<f64>)> = cues
            .iter()
            .filter_map(|id| match &show.cue(*id)?.kind {
                CueKind::StartStop(c) if c.action == StartStopAction::Start => {
                    let chosen = show.chosen_targets(*id, &c.targets);
                    let armed = |t: &CueId| show.cue(*t).is_some_and(|cue| !cue.disarmed);
                    Some(chosen.into_iter().filter(armed).map(move |t| (t, c.from)).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        for (target, from) in starting {
            let started = ahead(show, Some(target), false);
            if let (Some(from), Some(CueKind::Sound(s))) = (from, show.cue(target).map(|c| &c.kind))
                && !s.is_placeholder()
            {
                let path = jq_show::paths::resolve(media_dir, &s.file);
                let start = (from.max(s.start).clamp(0.0, MAX_SECS) * rate).round() as usize;
                let places = self.sound_places(s, &path, start);
                wanted.extend(places.into_iter().map(|place| (path.clone(), place)));
                cues.extend(started.into_iter().skip(1));
            } else {
                cues.extend(started);
            }
        }
        wanted
    }

    /// The files `cues` begin with, with the frames they start at; draws the orders of shuffled playlists.
    fn first_files(&mut self, cues: &[CueId]) -> Vec<(PathBuf, usize)> {
        let mut files = Vec::new();
        for &id in cues {
            match self.show.cue(id).map(|c| &c.kind) {
                Some(CueKind::Group(_)) => {}
                Some(CueKind::Playlist(p)) => {
                    let order = match self.drawn.get(&id).filter(|order| order.fits(p)) {
                        Some(order) => Some(order),
                        None => match Order::draw(p, &mut self.rng) {
                            Some(order) => Some(&*self.drawn.entry(id).insert_entry(order).into_mut()),
                            None => {
                                self.drawn.remove(&id);
                                None
                            }
                        },
                    };
                    let first = step_file(order, 0, p.items.len());
                    files.extend(each_place(first.and_then(|index| self.file_of(id, index))));
                }
                _ => files.extend(each_place(self.file_of(id, 0))),
            }
        }
        files
    }

    /// How much of the cues that can be started directly is loaded.
    pub fn preload(&self) -> PreloadState {
        self.preload
    }

    fn send(&mut self, f: impl FnOnce(&mut dyn Voices) -> Result<(), jq_engine::EngineError>) {
        let voices: &mut dyn Voices = match self.forward.as_deref_mut() {
            Some(virtual_engine) => virtual_engine,
            None => &mut self.engine,
        };
        if let Err(e) = f(voices) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }
}

/// Why a cue cannot be previewed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoPreview {
    /// Only sound cues can.
    NotSound,
    /// A sound cue without a file.
    Placeholder,
}

/// How a sound cue is heard in a preview: as in the show (its part of the
/// file, level with normalization and the show's limits, balance, speed and
/// pitch, its fade-in and end fade), without ducking, loops or the effect of
/// other cues. The host's preview plays it, and a remote device's (rendered
/// offline, `crates/jq-backend/src/remote/render.rs`), so both sound the same.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewSound {
    pub path: PathBuf,
    /// The cue, if it has parts: they arrange the file ([`PreviewSound::buffer`]).
    pub arranged: Option<Arc<SoundCue>>,
    /// Part of the cue in seconds, cue time; `end` `None` = to its end.
    pub start: f64,
    pub end: Option<f64>,
    /// Linear gain.
    pub gain: f32,
    pub pan: f32,
    /// File frames per output frame, and frequency factor.
    pub rate: f32,
    pub pitch: f32,
    /// Its fade-in and end fade in seconds (0: none), and their curves.
    pub fade_in: f64,
    pub end_fade: f64,
    pub fade_in_curve: Curve,
    pub end_fade_curve: Curve,
}

/// Seconds apart that still count as the same place in a preview: a position
/// given in seconds (rounded to the millisecond) lands on the cue's start or end.
const SAME_PLACE: f64 = 0.001;

impl PreviewSound {
    /// What the preview plays of `file`: the file, or the cue's arrangement of it.
    pub fn buffer(&self, file: Arc<AudioBuffer>) -> Arc<AudioBuffer> {
        match &self.arranged {
            Some(s) => parts::cue_buffer(s, file),
            None => file,
        }
    }

    /// Whether a voice from frame `start` of a buffer at `rate` frames a
    /// second fades in: the cue has a fade-in and it starts at the cue's
    /// start or after it (in the fade-in, at its level there). One from
    /// before the cue's start plays what lies before it as it is.
    pub fn fades_in(&self, start: usize, rate: f64) -> bool {
        self.fade_in > 0.0 && start as f64 >= (self.start.max(0.0) - SAME_PLACE) * rate
    }

    /// The voice playing frames `start`–`end` of `buffer` into the stereo
    /// pair at `output_channel`; `frames` gives the output frames of a time.
    /// The cue's fade-in and end fade are heard as in the show, as part of
    /// the file: the fade-in if it starts at the cue's start or after it
    /// ([`PreviewSound::fades_in`]), the end fade if it ends at the cue's
    /// end; it blends out over [`END_BLEND`].
    pub fn voice(
        &self,
        buffer: Arc<AudioBuffer>,
        start: usize,
        end: usize,
        output_channel: usize,
        frames: impl Fn(Duration) -> u32,
    ) -> VoiceParams {
        let rate = buffer.sample_rate() as f64;
        let near = |frame: usize, secs: f64| (frame as f64 - secs * rate).abs() <= SAME_PLACE * rate;
        let fades_in = self.fades_in(start, rate);
        let at_end = match self.end {
            Some(secs) => {
                near(end, secs) || (end >= buffer.frames() && secs * rate >= buffer.frames() as f64)
            }
            None => end >= buffer.frames(),
        };
        let mut params = VoiceParams::new(buffer);
        (params.start, params.end) = (start, Some(end));
        (params.gain, params.pan) = (self.gain, self.pan);
        params.out = VoiceOut::Direct(output_channel);
        params.end_blend_frames = frames(END_BLEND);
        (params.fade_in_curve, params.end_fade_curve) = (self.fade_in_curve, self.end_fade_curve);
        if fades_in {
            params.fade_in_frames = frames(secs(self.fade_in));
            params.fade_in_at = (self.start.max(0.0) * rate).round() as usize;
        }
        if at_end && self.end_fade > 0.0 {
            params.end_fade_frames = frames(secs(self.end_fade));
        }
        (params.rate, params.pitch) = (self.rate, self.pitch);
        params
    }
}

/// A file with the places it is read at, as one entry per place.
fn each_place(file: Option<(PathBuf, Vec<usize>)>) -> impl Iterator<Item = (PathBuf, usize)> {
    file.into_iter().flat_map(|(path, places)| places.into_iter().map(move |place| (path.clone(), place)))
}

/// The offset a sound cue plays at above its volume: its normalization,
/// plus its loudest part's level (its parts play that much below their
/// own, see [`parts::pieces`]), so the show's maximum counts that part.
fn normalize_of(s: &SoundCue) -> f64 {
    s.normalize_db.unwrap_or(0.0) + s.loudest_part_db()
}

/// Seconds a position reported at `at` is carried on to be right at `now`
/// (see [`Runner::position`]).
fn carried_on(at: Option<Instant>, now: Instant) -> f64 {
    at.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64().min(POSITION_SLACK))
}

/// When a position read at `now` was right. Reports are read up to some 15 ms
/// late (the wait between two ticks), which shows as one a little behind the
/// position `expected` by now: it is as old as it is behind. A little less, so
/// that the expectation, if it was ahead, comes back to the reports.
fn reported_at(expected: Option<f64>, frame: usize, per_sec: f64, now: Instant) -> Instant {
    let late = expected.map_or(0.0, |expected| (expected - frame as f64) / per_sec);
    match late > 0.0 && late < READ_LATE {
        true => now.checked_sub(secs(late * 0.95)).unwrap_or(now),
        false => now,
    }
}

/// Like [`AudioBuffer::is_ready_at`], but a frame past the end (nothing to
/// play) counts as ready too.
fn ready_at(buffer: &AudioBuffer, frame: usize) -> bool {
    frame >= buffer.frames() || buffer.is_ready_at(frame)
}

/// Where a position cue's `to` moves voice `a` (inside its start–end), at
/// `rate` frames a second. `None`: the voice is not moved (a playlist moves
/// only relative, a live cue not at all); `Some(None)`: the mark it names does not exist.
fn position_target(show: &Show, a: &Active, to: PositionTo, rate: f64) -> Option<Option<usize>> {
    if !a.plays_file() {
        return None;
    }
    let frames = |secs: f64| (secs.clamp(0.0, MAX_SECS) * rate).round() as usize;
    let marks: Vec<usize> = match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) if a.item.is_none() => {
            let mut marks: Vec<usize> = s.marks.iter().map(|&m| frames(m)).collect();
            marks.sort_unstable();
            marks
        }
        _ if matches!(to, PositionTo::Relative { .. }) => Vec::new(),
        _ => return None,
    };
    let target = match to {
        PositionTo::Absolute { secs } => Some(frames(secs)),
        PositionTo::Relative { secs } if secs >= 0.0 => Some(a.frame + frames(secs)),
        PositionTo::Relative { secs } => Some(a.frame.saturating_sub(frames(-secs))),
        PositionTo::Mark { index } => marks.get(index.wrapping_sub(1)).copied(),
        PositionTo::NextMark => marks.iter().copied().find(|&m| m > a.frame),
        PositionTo::PreviousMark => {
            // Right after a mark, the one before it (like a player's "back").
            let before = a.frame.saturating_sub(frames(PREVIOUS_MARK_GRACE));
            marks.iter().copied().rev().find(|&m| m < before)
        }
    };
    Some(target.map(|t| t.clamp(a.start_frame, a.end_frame)))
}

/// The cue's vamps in frames (sorted, inside start–end, overlaps dropped),
/// or else its loop over the whole range, with its gap between passes.
fn loop_regions(s: &SoundCue, start: usize, end: usize, frames: impl Fn(f64) -> usize) -> Vec<LoopRegion> {
    if s.vamps.is_empty() {
        let delay = match s.loop_gap {
            d if d < 0.0 => -(frames(-d) as i64),
            d if d > 0.0 => frames(d) as i64,
            _ => 0,
        };
        return match s.loop_mode.repeats() {
            Some(0) => vec![],
            repeats => vec![LoopRegion { start, end, repeats, delay }],
        };
    }
    let mut vamps: Vec<LoopRegion> = s
        .vamps
        .iter()
        .map(|v| LoopRegion { start: frames(v.start), end: frames(v.end).min(end), repeats: None, delay: 0 })
        // A vamp that ends before the start position is never reached.
        .filter(|l| l.start < l.end && l.end > start)
        .collect();
    vamps.sort_by_key(|l| l.start);
    let mut kept: Vec<LoopRegion> = Vec::with_capacity(vamps.len());
    for l in vamps {
        if kept.last().is_none_or(|k| k.end <= l.start) {
            kept.push(l);
        }
    }
    kept
}

/// `id` and the cues that start after it in the order they start (a group
/// with everything inside it), up to [`ARM_AHEAD`] steps with media. One
/// step is what starts at once: cues chained "with the start" count as one.
/// With `list`, the walk goes the way the GOs do (on to the next top-level
/// cue after a chain, to a go-to cue's target), else it ends with the
/// chain. Cues seen already end it too (a go-to back to the top of a loop).
fn ahead(show: &Show, id: Option<CueId>, list: bool) -> Vec<CueId> {
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let (mut steps, mut media) = (0, false);
    let mut next = id;
    while let Some(id) = next
        && seen.insert(id)
        && let Some(cue) = show.cue(id)
    {
        // A disarmed cue is passed over: nothing of it starts.
        if !cue.disarmed {
            out.push(id);
            out.extend(cue.descendants());
            media |= !cue.media_files().is_empty();
        }
        let top_level = |target: Option<CueId>| target.filter(|t| show.index_of(*t).is_some());
        let (to, together) = match &cue.kind {
            CueKind::GoTo(g) if (g.start || list) && !cue.disarmed => (top_level(g.target), g.start),
            _ if cue.follow.active => (show.next_after(id), effective_at(cue) == FollowWhen::Start),
            _ if list => (show.index_of(id).and_then(|i| show.cues.get(i + 1)).map(|c| c.id), false),
            _ => (None, false),
        };
        if !together && media {
            (steps, media) = (steps + 1, false);
            if steps == ARM_AHEAD {
                break;
            }
        }
        next = to;
    }
    out
}

/// [`Cue::effective_follow`] as playback times it: before the fade-out is as long before the end as that takes.
fn effective_at(cue: &Cue) -> FollowWhen {
    match (cue.effective_follow(), &cue.kind) {
        (FollowWhen::BeforeFadeOut, CueKind::Sound(sound)) => FollowWhen::BeforeEnd { secs: sound.fade_out },
        (FollowWhen::BeforeFadeOut, CueKind::Live(live)) => FollowWhen::BeforeEnd { secs: live.fade_out },
        (at, _) => at,
    }
}

/// Where a step takes a send that is going to `going`. From silence, a step up starts at the show's minimum `min`; one
/// down to it or below is silence.
fn send_step(going: f64, step: f64, min: f64) -> f64 {
    let level = going.max(min) + step;
    if level <= min { SILENCE_DB } else { level.min(BusSend::MAX_DB) }
}

/// The busses the playlist that waits in the gap `timer` times is heard on; `None` for any other timer.
fn gap_busses(show: &Show, timer: &Timer) -> Option<Vec<BusSend>> {
    match show.cue(timer.cue).map(|cue| &cue.kind) {
        Some(CueKind::Playlist(p)) if matches!(timer.kind, TimerKind::Item { .. }) => {
            Some(show.heard_sends(&p.busses))
        }
        _ => None,
    }
}

/// What a press on a soundboard button does. What it is for may be gone: then the runner says so.
pub fn press_of(button: &BoardButton) -> Action {
    match &button.content {
        ButtonContent::Cue(cue) => Action::StartCue(cue.id),
        ButtonContent::Link(link) => Action::StartCue(link.cue),
        ButtonContent::Action(button) => button.action.into(),
    }
}

/// The stopwatch a remote control means: by its id or its name, ignoring case.
pub(crate) fn stopwatch_named<'a>(show: &'a Show, name: &str) -> Option<&'a Stopwatch> {
    let lower = name.to_lowercase();
    show.stopwatches.iter().find(|w| w.id == name || w.name.to_lowercase() == lower)
}

/// Whether dropping `events` frees a buffer: one of a voice that is gone, which neither the cache nor another voice holds.
fn frees_buffer(events: &[Event]) -> bool {
    events.iter().any(|event| {
        matches!(event, Event::Finished { buffer, .. } | Event::Rejected { buffer, .. } if Arc::strong_count(buffer) == 1)
    })
}

/// The cue's own volume, without what a volume cue set.
fn own_volume(show: &Show, a: &Active) -> f64 {
    match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) => s.volume_db,
        Some(CueKind::Live(l)) => l.volume_db,
        Some(CueKind::Playlist(p)) => p.volume_db,
        _ => 0.0,
    }
}

/// The cue's (or playlist item's) own pan, without what a pan cue set.
fn own_pan(show: &Show, a: &Active) -> f64 {
    match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) => s.pan,
        Some(CueKind::Live(l)) => l.pan,
        Some(CueKind::Playlist(p)) => item_offset_pan(p, item_file(a)).1,
        _ => 0.0,
    }
}

/// The envelope of the cue's own level (live edits are in the trim).
fn own_gain(a: &Active) -> f32 {
    if a.base_db <= SILENCE_DB { 0.0 } else { db_to_gain(a.base_db as f32) }
}

/// The envelope at which the voice plays at cue volume `volume_db`: that is
/// absolute, so the envelope makes up for the trim.
fn level_gain(limits: &jq_show::LevelLimits, volume_db: f64, normalize_db: f64, trim_db: f64) -> f32 {
    limits.level(volume_db, normalize_db).map_or(0.0, |db| db_to_gain((db - trim_db) as f32))
}

/// The trim the fade envelope makes up for. A cue edited to silence has none
/// (it would take +100 dB): its fade target plays once its volume is raised
/// again, not that much over it.
fn envelope_trim_db(a: &Active) -> f64 {
    if a.trim_db == SILENCE_DB - a.base_db { 0.0 } else { a.trim_db }
}

/// The playlist file a voice plays (0 for a sound cue's).
fn item_file(a: &Active) -> usize {
    a.item.map_or(0, |item| item.file)
}

/// Offset below the playlist's volume (normalization plus the item's gain)
/// and pan of the playlist's item `file`.
fn item_offset_pan(p: &jq_show::PlaylistCue, file: usize) -> (f64, f64) {
    let Some(item) = p.items.get(file) else { return (0.0, p.pan) };
    let o = &item.overrides;
    (item.normalize_db.unwrap_or(0.0) + o.gain_db, o.pan.unwrap_or(p.pan))
}

/// The cue `by` with what is inside it (`tree`) still runs or has something to come. What was cut off no longer counts:
/// a cue started right after a stop is not ducked by the last moment of what that ended. Nor does what fades out for an
/// exclusive cue, which is at its full level from its first frame.
fn still_ducks(
    by: CueId,
    tree: &HashSet<CueId>,
    active: &[Active],
    timers: &[Timer],
    fading: &[Fading],
    follows: &[GroupFollow],
) -> bool {
    active.iter().any(|a| tree.contains(&a.cue) && !a.is_cut_off() && !a.excluded)
        || fading.iter().any(|f| tree.contains(&f.cue))
        || follows.iter().any(|f| f.group == by)
        // (A follow timer that starts it again is none of this run.)
        || timers.iter().any(|t| tree.contains(&t.cue) && (t.cue != by || t.kind != TimerKind::Follow))
}

/// The next cue of `follow` if it waits for the end: to start then, or
/// some time later.
fn at_end(follow: Option<(CueId, FollowWhen)>) -> Option<Next> {
    match follow? {
        (cue, FollowWhen::End) => Some(Next { cue, wait: Duration::ZERO }),
        (cue, FollowWhen::AfterEnd { secs: wait }) => Some(Next { cue, wait: secs(wait) }),
        _ => None,
    }
}

/// Nothing follows the voice any more: neither the next cue nor the next
/// playlist item.
fn cancel_follow(a: &mut Active) -> VoiceId {
    a.follow = None;
    a.near_end = None;
    a.on_exit.clear();
    a.end_items();
    a.voice
}

/// When something due at `at` and noticed `now` counts as having happened
/// (see [`CATCH_UP`]).
fn caught_up_to(at: Instant, now: Instant) -> Instant {
    if now.saturating_duration_since(at) < CATCH_UP { at } else { now }
}

/// Seconds from the show or settings as a duration; negative and NaN are 0.
// Not `clamp`: it keeps NaN, which `from_secs_f64` panics on.
#[allow(clippy::manual_clamp)]
pub(crate) fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s.max(0.0).min(MAX_SECS))
}
