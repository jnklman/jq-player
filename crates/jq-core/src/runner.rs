//! Show controller: cue list, playhead and the cue logic on top of the engine.
//! Keyboard, MIDI, OSC and buttons all end up as an [`Action`]. What the [`Runner`] does is divided among the
//! modules below; here are its own state, what each action does, the tick that carries everything on, and changes
//! to the show and settings.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{Controller, Curve, Event, Held, Shape, VoiceId, db_to_gain};
use jq_show::{
    Cue, CueId, CueKind, ExitLoop, FadeCurve, FadeDomain, FadeShape, MediaPlace, PageId, SILENCE_DB, Show,
    SoundCue, Stopwatch, StopwatchAction, Targets, VolumeAction, VolumeCue,
};

use crate::busses::Slots;
use crate::ducks::{Ducks, Way as DuckWay};
use crate::faders::{BusLog, Faders};
use crate::forward::{VirtualEngine, Voices};
use crate::inputs::{InputEngine, Inputs};
use crate::loader::{BufferCache, MediaLoader};
use crate::meters::{LevelMeter, MeterOf, Meters};
use crate::midi::MidiSink;
use crate::mirror::Mirror;
use crate::notice::{CueName, Notice};
use crate::order::Order;
use crate::osc::{OscOut, same_name};
use crate::preload::PreloadState;
use crate::settings::{LocalSettings, LtcOut};
use crate::watch::Stamps;

mod action;
mod active;
mod busses;
mod clock;
mod drift;
mod ducks;
mod effects;
mod follow;
mod inputs;
mod load;
mod messages;
mod mirror;
mod playlist;
mod preview;
mod renumber;
mod repair;
mod shown;
mod snapshot;
mod standby;
mod start;
mod state;
mod stretchers;
mod taps;
mod targets;
mod timecode;
mod triggers;
mod undo;
mod ways;

pub use action::{Action, Control, EffectTo, press_of};
use active::{
    Active, ChainOf, Fading, GroupFollow, SpeedSet, Timer, TimerKind, cancel_follow, find_voice, item_file,
};
use busses::LostSend;
use clock::EngineClock;
use follow::Following;
use load::{HeldEffects, PendingMove};
use messages::HeldMessages;
pub use messages::{HeldMessage, OutgoingMessage};
use playlist::item_offset_pan;
use preview::Preview;
pub use preview::{NoPreview, PreviewSound};
use repair::Repairs;
use shown::Shown;
pub use state::{
    ActiveState, BusState, EffectState, EffectValueState, FadeOut, FadingState, FollowState, GapState,
    ItemState, LiveState, LoopGapState, PassState, PreviewState, RepeatState, State, StopwatchState,
    TailState, WaitingState,
};
pub use taps::EffectTap;
use taps::Taps;
use targets::JUMP_CROSSFADE;
pub use timecode::TimecodeState;
use timecode::{TestVoice, WallClock};
use triggers::Begin;
pub(crate) use triggers::VoiceTrigger;
use undo::{Oops, Undo};
use ways::{AllWays, Noted};

/// Longest time a show value is taken as (about 115 days): anything longer
/// is a typo, and must neither panic nor overflow `Instant`.
pub(crate) const MAX_SECS: f64 = 1e7;
/// How long a soundboard page stays open before its buttons are loaded ahead
/// of others, so leafing through the pages loads nothing.
const PAGE_SETTLES: Duration = Duration::from_millis(300);
/// A waiting time that ran out less than this long ago counts as noticed
/// late: what follows counts from when it was due, so the delays of a long
/// chain do not add up. After a longer stall it counts from now.
const CATCH_UP: Duration = Duration::from_millis(100);
/// A jump heard within this time has not kept the times of its voice waiting.
const HEARD_AT_ONCE: Duration = Duration::from_millis(40);
/// Timers of one tick counted from when they were due at most; after them
/// from now, so a loop of tiny waits ends the tick.
const CATCH_UP_TIMERS: usize = 64;
/// Longest the busses wait for the voices a show reset stops before they go back to their saved levels: a muted one
/// opened earlier would let the end of a cue through.
const RESET_WAIT: Duration = Duration::from_millis(100);
/// GOs whose first cue is remembered for [`FollowState::root`].
const ROOTS_KEPT: usize = 64;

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
// And every effect of a chain, and every band of an equalizer.
const _: () = assert!(jq_show::MAX_EFFECTS == jq_engine::MAX_EFFECTS);
const _: () = assert!(jq_show::MAX_BANDS == jq_engine::MAX_BANDS);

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

pub struct Runner {
    show: Shown,
    media: MediaPlace,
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
    /// What rings on: voices whose sound has come to its end while the tail of their effects is still heard, the latest
    /// last (see [`effects`]).
    tails: Vec<Active>,
    /// Where what moves of all of them is.
    ways: AllWays,
    /// The engine had no room for the effects of a voice (see [`Runner::sync_effects`]).
    effects_behind: bool,
    /// The number of the last move of effects a cue made, also in a fast-forward (see
    /// [`crate::effects::live::LiveEffects`]).
    last_effect_move: u64,
    /// The cues whose compressors and limiters take something away, or did, each with the voice that is metered.
    reduced: Vec<(CueId, VoiceId)>,
    /// The effects somebody looks at.
    taps: Taps,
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
    /// Groups a cue follows, until nothing in the group runs.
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
    /// What that GO changed.
    undo: Undo,
    /// The GO an oops fades out, and when that fade ends.
    oops_until: Option<(u64, Instant)>,
    /// The cues the last oops faded out (with what is inside them): a GO that comes to one of them while it still
    /// fades starts it again from the top, as a GO on it does, also by its chain.
    oops_faded: Vec<CueId>,
    /// The cues whose last start by hand ([`Action::StartCue`]) ends with a release ([`Action::ReleaseCue`]).
    releases: HashSet<CueId>,
    /// Those of them that were not let go of yet, as long as they run.
    held: Vec<CueId>,
    /// What MIDI and OSC cues would have sent, while that is held back.
    messages: HeldMessages,
    /// For telling another runner what is done here, or doing what another one tells.
    mirror: Mirror,
    /// For coming to what the other one is, where the two have come apart.
    repairs: Repairs,
    /// For playing at the same places as the other one.
    following: Following,
    /// When what the engine tells was so.
    clock: EngineClock,
    /// What the time of day is, for timecode.
    wall: WallClock,
    /// The number of the last voice that sends timecode (see [`timecode`]).
    last_sender: u64,
    /// The test signal, and the output it tries.
    timecode_test: Option<(TestVoice, LtcOut)>,
    /// The output for LTC as the engine was told.
    ltc_told: Option<LtcOut>,
    /// See [`Runner::set_reverb_cost`].
    reverb_cost: Option<f64>,
    /// See [`Runner::set_stretchers`].
    stretchers: Option<usize>,
    /// GOs taken on the playhead cue (Repeat); any playhead move resets it.
    repeat_done: u32,
    /// The cue each recent GO started first, and whether it was a direct
    /// start (hotkey, OSC): such cues cannot all be armed, so loading one on
    /// the spot is no warning.
    roots: Vec<(u64, CueId, bool)>,
    /// Go-to and start cues starting their targets in the current call.
    goto_depth: u32,
    /// What a trigger is starting in the current call begins then.
    begin: Option<Begin>,
    /// Voices to stop at that time, as another one of their cue begins (see [`Runner::stop_for_next`]).
    late_stops: Vec<(Instant, VoiceId)>,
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
    /// A fast-forward jumps over whole passes of a repeating playlist (see `load::RepeatSkip`); tests compare with it
    /// off.
    pub(crate) skip_repeats: bool,
}

impl Runner {
    pub fn new(
        show: Show,
        media: impl Into<MediaPlace>,
        settings: LocalSettings,
        engine: Controller,
        loader: Arc<dyn MediaLoader>,
    ) -> Self {
        let rate = engine.config().sample_rate;
        let now = Instant::now();
        let mut runner = Self {
            playhead: show.playable_from(0),
            show: Shown::new(show),
            media: media.into(),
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
            tails: Vec::new(),
            ways: AllWays::default(),
            effects_behind: false,
            last_effect_move: 0,
            reduced: Vec::new(),
            taps: Taps::default(),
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
            undo: Undo::default(),
            oops_until: None,
            oops_faded: Vec::new(),
            releases: HashSet::new(),
            held: Vec::new(),
            messages: HeldMessages::default(),
            mirror: Mirror::default(),
            repairs: Repairs::default(),
            following: Following::new(now),
            clock: EngineClock::default(),
            wall: WallClock::default(),
            last_sender: 0,
            timecode_test: None,
            ltc_told: None,
            reverb_cost: None,
            stretchers: None,
            repeat_done: 0,
            roots: Vec::new(),
            goto_depth: 0,
            begin: None,
            late_stops: Vec::new(),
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
        runner.sync_timecode(now);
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
        self.follow_items(&show);
        let going: Vec<CueId> = (self.group_follows.iter().map(|f| f.group))
            .filter(|group| self.is_running_inside(*group))
            .collect();
        self.show = Shown::new(show);
        // What waited to start a cue that is gone would only keep the show running.
        let there = &self.show;
        self.timers.retain(|timer| there.cue(timer.cue).is_some());
        // A running group deleted or dissolved, or its last cue that runs deleted or moved out of it: what is left of
        // it would count as over at once, and the edit would start its next cue.
        let mut follows = std::mem::take(&mut self.group_follows);
        follows.retain(|f| {
            self.show.cue(f.group).is_some_and(Cue::is_group)
                && (self.is_running_inside(f.group) || !going.contains(&f.group))
        });
        self.group_follows = follows;
        let show = &self.show;
        self.stopwatches.retain(|id, _| show.stopwatch(id).is_some());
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

    /// The time by which moves are counted: that of a fast-forward under way, or else of now.
    fn clock(&self) -> Instant {
        self.forward.as_deref().map_or(self.now, VirtualEngine::now)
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
        let (show, media) = (&self.show, &self.media);
        let path_of = |a: &Active| {
            let files = show.cue(a.cue)?.media_files();
            Some(media.resolve(files.get(item_file(a))?))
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

    /// Whether something that sounds, is paused or fades out reads the file at `path`, the preview included.
    pub fn plays_file(&self, path: &Path) -> bool {
        let of = |playing: &Active| {
            let files = self.show.cue(playing.cue)?.media_files();
            Some(self.media.resolve(files.get(item_file(playing))?))
        };
        let sounds =
            self.active.iter().chain(&self.tails).any(|playing| of(playing).is_some_and(|of| of == path));
        sounds || self.preview.as_ref().is_some_and(|preview| preview.voice.is_some() && preview.path == path)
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
        let id = cue.id;
        let Some(link) = self.show.cue(id).map(|c| c.link) else { return false };
        cue.link = link;
        self.show.change(|show| {
            if let Some(c) = show.cue_mut(id) {
                *c = cue;
            }
            show.spread_link(id);
        });
        self.inputs.follow_show(&self.show);
        self.sync_inputs();
        self.apply_live_edits();
        self.follow_duck_edits(&ducked);
        true
    }

    /// Lets running sound, live and playlist cues follow edits to their volume,
    /// normalization, pan, speed, busses, effects and timecode, so they can be set while listening (ducking as well, see
    /// [`Runner::follow_duck_edits`]), and what rings on. Other fields apply on the next GO, also a live cue's input.
    fn apply_live_edits(&mut self) {
        let mut trims = Vec::new();
        let mut pans = Vec::new();
        let mut speeds = Vec::new();
        for a in self.active.iter_mut().chain(&mut self.tails) {
            // Rate, pitch and transposition of sound and playlist cues; a
            // value changed on the cue replaces what a rate cue set.
            // (An item taken out of its list keeps what it had.)
            let removed = a.item.is_some_and(|item| item.removed);
            let own = match self.show.cue(a.cue).map(|c| &c.kind) {
                Some(CueKind::Playlist(_)) if removed => None,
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
                Some(CueKind::Playlist(p)) if removed => (p.volume_db, a.normalize_db, a.pan),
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
            let pitch = self.pitch_for(v, rate, pitch);
            self.send(|e| e.set_speed(v, rate, pitch));
        }
        self.apply_sends();
        self.sync_effects();
        self.follow_timecode_edits();
    }

    /// After the show folder moved; files are armed again from there.
    pub fn set_media_place(&mut self, media: impl Into<MediaPlace>) {
        self.media = media.into();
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
    /// keeps running), the GO count of Repeat, what an oops takes back of the last GO, the GO lockout and the last
    /// panic, the orders drawn for shuffled playlists to come and the files
    /// being imported. Only while idle: running cues are not handed over, but for those that fade a bus.
    /// The busses `next` has set up itself, from the show and the settings; if it is the same show they get their live
    /// levels, mutes and effects, and a running fade goes on for the time it had left, with its cue (or stands, paused with
    /// it). Meters still up go to 0. The inputs have new routes ([`Runner::input_routes`]), as `next` has another engine;
    /// what is known of their devices goes on.
    pub fn carry_over(&mut self, next: &mut Runner) {
        self.meters.retain(|_| false);
        next.meters = std::mem::take(&mut self.meters);
        (next.stretchers, next.reverb_cost) = (self.stretchers, self.reverb_cost);
        if next.show.id == self.show.id {
            // What is tried goes on (the settings dialog is still open).
            next.preview_level = self.preview_level;
            next.slots.tried = self.slots.tried.take();
            self.inputs.carry_over(&mut next.inputs);
            next.sync_inputs();
            self.faders.follow_edit(&self.show, &next.show);
            let (slots, now) = (&self.slots, self.now);
            let fade = |bus: &str, last: &_| slots.fade(bus, last, now);
            next.faders = self.faders.carried(&next.show, fade, (now, next.now));
            next.last_effect_move = next.last_effect_move.max(self.last_effect_move);
            next.sync_busses();
            let (from, to) = (self.now, next.now);
            let there = |at: Instant| to.checked_sub(from.saturating_duration_since(at)).unwrap_or(to);
            // (Their moves keep their numbers.) What a load holds is not handed over.
            for mut f in std::mem::take(&mut self.fading) {
                f.chains.retain(|chain| match &chain.of {
                    ChainOf::Bus(bus) => {
                        !chain.loaded && next.faders.effects(bus).is_some_and(|live| live.has(chain.id))
                    }
                    ChainOf::Voice(_) => false,
                });
                let fades = f.bus.as_ref().is_some_and(|bus| bus.moving(&next.faders).is_some());
                let goes_on = fades || !f.chains.is_empty();
                if goes_on && next.show.cue(f.cue).is_some() {
                    (f.started, f.paused_at) = (there(f.started), f.paused_at.map(there));
                    next.fading.push(f);
                }
            }
        }
        if next.show.id == self.show.id {
            // Its voices are gone, but what it did to busses and stopwatches can still be taken back.
            next.last_list_go = self.last_list_go;
            next.undo = std::mem::take(&mut self.undo);
            next.undo.call_off();
        }
        next.last_go_id = next.last_go_id.max(self.last_go_id);
        next.roots = std::mem::take(&mut self.roots);
        next.stopwatches = std::mem::take(&mut self.stopwatches);
        next.stopwatches.retain(|id, _| next.show.stopwatch(id).is_some());
        next.repeat_done = if next.playhead == self.playhead { self.repeat_done } else { 0 };
        (next.last_go, next.go_rejected, next.panic_until) =
            (self.last_go, self.go_rejected, self.panic_until);
        next.drawn = std::mem::take(&mut self.drawn);
        next.page = self.page;
        next.played = std::mem::take(&mut self.played);
        next.importing = std::mem::take(&mut self.importing);
        next.messages = std::mem::take(&mut self.messages);
        next.mirror = std::mem::take(&mut self.mirror);
        next.wall = std::mem::take(&mut self.wall);
        next.arm();
    }

    pub fn settings(&self) -> &LocalSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: LocalSettings) {
        let replan = settings.preload_memory_mb != self.settings.preload_memory_mb;
        let reroute = settings.output_routing != self.settings.output_routing
            || settings.output_levels != self.settings.output_levels
            || settings.taken_channels() != self.settings.taken_channels();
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

    /// True if no cue is running or waiting for its pre-wait, nor one still to follow. What rings on does not count.
    pub fn is_idle(&self) -> bool {
        self.active.is_empty() && self.timers.is_empty() && self.group_follows.is_empty()
    }

    /// Like [`Runner::is_idle`], and nothing rings on, of a cue or on a bus, and neither a preview nor the test signal
    /// plays.
    pub fn is_quiet(&self) -> bool {
        self.is_idle()
            && self.tails.is_empty()
            && self.preview.is_none()
            && !self.slots.sound()
            && self.timecode_test.is_none()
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
            || self.timecode_test.is_some()
    }

    /// Where OSC cues send to; without one they report an error.
    pub fn set_osc_out(&mut self, out: Box<dyn OscOut>) {
        self.osc_out = Some(out);
    }

    /// Where MIDI cues send to; `None` = no output (they report an error).
    pub fn set_midi_out(&mut self, out: Option<Box<dyn MidiSink>>) {
        self.midi_out = out;
    }

    pub fn playhead_cue(&self) -> Option<CueId> {
        self.playhead.map(|i| self.show.cues[i].id)
    }

    /// The cues in no group (the list's, then the own ones of soundboard and triggers) that run, are paused or wait to
    /// start, themselves or something inside them.
    pub fn running_roots(&self) -> Vec<CueId> {
        let runs = |cue: &&Cue| self.is_running(cue.id) || (cue.is_group() && self.is_running_tree(cue.id));
        self.show.roots().filter(runs).map(|cue| cue.id).collect()
    }

    /// Whether the cue runs, is paused or waits to start, itself or (a group) something inside it.
    pub fn runs(&self, cue: CueId) -> bool {
        self.is_running_tree(cue)
    }

    /// GOs dropped by the GO lockout so far ([`State::go_rejected`]).
    pub fn go_rejected(&self) -> u32 {
        self.go_rejected
    }

    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Does `action` ([`Runner::handle`]).
    fn act(&mut self, action: Action, now: Instant) {
        // (A cue of a fast-forward may have its second trigger do something.)
        if self.forward.is_none() {
            self.now = now;
        }
        self.flush_busses();
        match action {
            Action::Go if self.go_resets() => {
                if !self.go_locked_out(now) {
                    self.act(Action::ResetShow, now);
                    self.last_go = Some(now);
                }
            }
            Action::Go => self.go(now),
            Action::StopAll => self.stop_all(),
            Action::FadeAll => self.fade_all(self.settings.fade_all, now),
            Action::Panic => self.panic(self.panic_fade(now), now),
            Action::Oops => match self.oops(now) {
                Some(Oops::TakesBack(go, cue)) => self.take_back(go, cue, self.oops_fade(go, now), now),
                Some(Oops::TooLate(cue)) => {
                    if let Some(cue) = self.show.cue(cue) {
                        self.notices.push(Notice::TooLateToTakeBack { cue: CueName::of(&self.show, cue) });
                    }
                }
                None => {}
            },
            Action::ResetShow => {
                self.stop_all();
                (self.panic_until, self.last_list_go, self.oops_until) = (None, None, None);
                self.oops_faded.clear();
                self.undo = Undo::default();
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
                        self.notices
                            .push(Notice::Disarmed { cue: CueName::of(&self.show, &self.show.cues[i]) });
                    } else {
                        self.move_playhead(i);
                        self.go(now);
                    }
                }
            }
            Action::LoadAt(id, ms) => {
                self.apply(Control::LoadAt { cue: Some(id), secs: ms as f64 / 1000.0 }, now);
            }
            Action::StartAt(id, ms) => {
                self.apply(Control::StartAt { cue: Some(id), secs: ms as f64 / 1000.0 }, now);
            }
            Action::FadeCue(id) => self.fade_cue(id, Some(self.settings.fade_all), now),
            Action::FadeBoard => {
                for id in self.fading_board() {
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
                self.held.retain(|held| *held != id);
                if cue.release_trigger {
                    self.releases.insert(id);
                    self.held.push(id);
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
            Action::Preview(id) => self.toggle_preview(id, None),
            Action::StopPreview => self.stop_preview(),
            // What follows it does not start any more: the operator broke off the chain.
            Action::StopCue(id) => self.stop_hit(&self.cue_hit(id), None),
            Action::PauseCue(id) => self.pause(Some(&self.with_descendants(id)), true, now),
            Action::ResumeCue(id) => self.pause(Some(&self.with_descendants(id)), false, now),
            Action::TogglePauseCue(id) => {
                let ids = self.with_descendants(id);
                self.pause(Some(&ids), self.toggle_pauses(Some(&ids)), now);
            }
            Action::PauseAll => self.pause(None, true, now),
            Action::ResumeAll => self.pause(None, false, now),
            Action::TogglePauseAll => self.pause(None, self.toggle_pauses(None), now),
            Action::RestartCue(id) => {
                self.remove_now(&self.with_descendants(id));
                let go = self.new_go(id, true);
                self.trigger(id, now, true, go);
            }
            Action::ExitLoopCue(id) => {
                self.exit_loops(&self.with_descendants(id), ExitLoop::default());
            }
            Action::ReleaseCue(id) => {
                self.held.retain(|held| *held != id);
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
            Action::VolumeUp(_)
            | Action::VolumeDown(_)
            | Action::PanLeft(_)
            | Action::PanRight(_)
            | Action::RateUp(_)
            | Action::RateDown(_) => {
                if let Some(control) = self.step_of(action) {
                    self.apply(control, now);
                }
            }
        }
    }

    /// The step by the settings that `action` stands for.
    fn step_of(&self, action: Action) -> Option<Control> {
        let (volume, pan, rate) =
            (self.settings.volume_step_db.abs(), self.settings.pan_step.abs(), self.settings.rate_step.abs());
        let (fade, relative) = (0.0, true);
        let faster = |cue, rate| Control::Rate { cue, rate: Some(rate), transpose: None, relative, fade };
        Some(match action {
            Action::VolumeUp(cue) => Control::Volume { cue, db: volume, fade, relative },
            Action::VolumeDown(cue) => Control::Volume { cue, db: -volume, fade, relative },
            Action::PanLeft(cue) => Control::Pan { cue, pan: -pan, fade, relative },
            Action::PanRight(cue) => Control::Pan { cue, pan, fade, relative },
            Action::RateUp(cue) => faster(cue, rate),
            Action::RateDown(cue) => faster(cue, -rate),
            _ => return None,
        })
    }

    /// The seconds a panic now fades out over; `None`: it stops at once.
    fn panic_fade(&self, now: Instant) -> Option<f64> {
        let again = self.panic_until.is_some_and(|until| now < until);
        Some(self.settings.panic_fade).filter(|fade| !again && !secs(*fade).is_zero())
    }

    fn panic(&mut self, fade: Option<f64>, now: Instant) {
        match fade.map(secs) {
            None => {
                self.panic_until = None;
                self.stop_all();
            }
            Some(fade) => {
                self.panic_until = Some(now + fade);
                self.fade_all_out(fade, self.curve(&self.settings.panic_curve), now);
            }
        }
    }

    /// The soundboard's own cues that run and are not on their way out.
    fn fading_board(&self) -> Vec<CueId> {
        let running = |cue: &&Cue| {
            let tree = self.with_descendants(cue.id);
            self.active.iter().any(|a| tree.contains(&a.cue) && !a.stopping)
                || self.tails.iter().any(|a| tree.contains(&a.cue) && !a.stopping)
                || self.timers.iter().any(|t| tree.contains(&t.cue))
        };
        self.show.board_cues().filter(running).map(|cue| cue.id).collect()
    }

    /// The GO `go` has something that plays (not paused) or runs its time.
    fn go_plays(&self, go: u64) -> bool {
        self.active.iter().any(|a| a.go == go && a.paused_at.is_none())
            || self.timers.iter().any(|t| t.go == go && t.paused.is_none())
            || self.fading.iter().any(|f| f.go == go && f.paused_at.is_none())
    }

    /// The cues these GOs hold: what runs of them, waits or moves.
    fn cues_of_gos(&self, gos: &[u64]) -> Vec<CueId> {
        let mut cues: Vec<CueId> = (self.active.iter().filter(|a| gos.contains(&a.go)).map(|a| a.cue))
            .chain(self.timers.iter().filter(|t| gos.contains(&t.go)).map(|t| t.owner))
            .chain(self.fading.iter().filter(|f| gos.contains(&f.go)).map(|f| f.cue))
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
        self.stop_tails(|a| a.go == go);
        self.timers.retain(|t| t.go != go);
        self.end_fadings(|f| f.go == go);
        self.group_follows.retain(|f| f.go != go);
        self.repairs.forget(|_, of| of == go);
        self.end_ducks();
    }

    /// Takes out the running cues that move something or wait; the busses, sends and effects they fade stay where they are.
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
        let chains: Vec<_> = ended.iter().flat_map(|f| &f.chains).cloned().collect();
        self.freeze_effects(&chains);
        ended
    }

    /// [`Action::Oops`]: what the last GO on the list started and still runs or waits to start fades out over the
    /// panic time (stops at once with none, or on a second oops while that fade runs), and what it changed goes back in
    /// the same time (see [`undo`]); the playhead goes back to the GO's cue, if it is still in the list. `fade`: see [`Runner::oops_fade`].
    fn take_back(&mut self, go: u64, cue: CueId, fade: Option<f64>, now: Instant) {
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
        self.oops_faded = ids.iter().flat_map(|id| self.with_descendants(*id)).collect();
        self.oops_until = fade.map(|fade| (go, now + secs(fade)));
        self.repairs.forget(|_, of| of == go);
        if let Some(fade) = fade {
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
        } else {
            self.stop_hit(&self.cues_hit(ids), None);
        }
        // What of it only rings on, whether or not its cue runs.
        match fade {
            None => self.stop_tails(|a| a.go == go),
            Some(fade) => {
                let curve = self.curve(&self.settings.fade_all_curve);
                self.fade_tails(|a| a.go == go, |_| secs(fade), curve, now);
            }
        }
        let taken_back = self.undo.go == go;
        self.undo_changes(go, fade, now);
        if let Some(i) = self.show.index_of(cue) {
            self.set_playhead(i);
            if taken_back && self.playhead_cue() == Some(cue) {
                self.repeat_done = self.undo.repeat_done;
            }
        }
    }

    /// The seconds an oops of the GO `go` now fades out over; `None`: it stops at once.
    fn oops_fade(&self, go: u64, now: Instant) -> Option<f64> {
        let again = self.oops_until.is_some_and(|(of, until)| of == go && now < until);
        Some(self.settings.panic_fade).filter(|fade| !again && *fade > 0.0)
    }

    /// Applies `control` ([`Runner::control`]).
    fn apply(&mut self, control: Control, now: Instant) {
        self.now = now;
        if !matches!(
            control,
            Control::BusLevel { .. }
                | Control::BusMute { .. }
                | Control::BusEffectOff { .. }
                | Control::BusEffect { .. }
                | Control::BusReset { .. }
        ) {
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
            Control::BusEffectOff { bus, effect, off } => {
                if let Some(effect) = self.show.bus(&bus).and_then(|bus| self.faders.effect_of(bus, effect)) {
                    let off = off.unwrap_or_else(|| !self.faders.is_effect_off(&bus, &effect));
                    self.faders.switch_effect(&bus, &effect, Some(off), now);
                }
            }
            Control::CueEffect { cue, effect, to, fade } => {
                self.move_effects(&self.cue_hit(cue), effect, to, secs(fade));
            }
            Control::BusEffect { bus, effect, to, fade } => {
                self.move_bus_effect(&bus, effect, to, secs(fade), now);
            }
            Control::BusReset { bus } => self.faders.reset(bus.as_deref()),
            Control::FadeAll { time } => self.fade_all(time.max(0.0), now),
            Control::LoadAt { cue, secs } | Control::StartAt { cue, secs } => {
                let start = matches!(control, Control::StartAt { .. });
                if let Some(id) = cue.or_else(|| self.playhead_cue()) {
                    let _ = self.load_at(id, secs, start, now);
                }
            }
            Control::FadeCue { cue, time } => self.fade_cue(cue, Some(time.max(0.0)), now),
            // Over a time each goes along the curve a new cue of its kind has.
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
            Control::Stopwatch { watch, action } => self.stopwatch(&watch, action, now),
        }
    }

    /// Starts, stops or resets one of the show's stopwatches (by id).
    pub(crate) fn stopwatch(&mut self, id: &str, action: StopwatchAction, now: Instant) {
        if self.show.stopwatch(id).is_none() {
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
        if self.mirror.call.is_some() {
            let own = (w.elapsed(self.now).as_secs_f64(), w.since.is_some());
            let told = self.mirror.stopwatch(id, own);
            if told != own {
                *w = Watch { since: told.1.then_some(self.now), total: secs(told.0) };
            }
        }
    }

    /// Stops the cues `ids` at once and forgets them, so nothing of them
    /// follows any more and they can start again right away.
    fn remove_now(&mut self, ids: &[CueId]) {
        // Also what a cue outside (one that was moved since) is still to start inside a group.
        let inside = ids.get(1..).unwrap_or_default();
        self.timers.retain(|t| !ids.contains(&t.owner) && !inside.contains(&t.cue));
        self.repairs.forget(|cue, _| ids.contains(&cue));
        self.end_moves(ids);
        self.group_follows.retain(|f| !ids.contains(&f.group));
        let voices: Vec<VoiceId> =
            self.active.iter().filter(|a| ids.contains(&a.cue)).map(|a| a.voice).collect();
        self.active.retain(|a| !ids.contains(&a.cue));
        self.stop_tails(|a| ids.contains(&a.cue));
        for v in voices {
            self.stop_for_next(v);
        }
        self.end_ducks_of(|duck| ids.contains(&duck.by));
    }

    /// Processes engine events and due timers. Call regularly (every few ms).
    pub fn tick(&mut self, now: Instant) {
        // Left over if a call panicked halfway (the show thread goes on):
        // nothing would be armed any more.
        (self.firing, self.goto_depth, self.begin) = (0, 0, None);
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
        if !self.held.is_empty() && self.forward.is_none() {
            let held = std::mem::take(&mut self.held);
            self.held = held.into_iter().filter(|cue| self.is_running_tree(*cue)).collect();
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
                        let begun = if a.waits && !a.loading { caught_up_to(a.begins, now) } else { now };
                        let at = a.paused_at.unwrap_or(begun);
                        a.waits = false;
                        let played = a.frame.saturating_sub(a.start_frame) as f64
                            / rate
                            / (a.rate_now as f64).max(0.01);
                        a.started = Some(at.checked_sub(secs(played)).unwrap_or(at));
                    }
                    self.preview_event(&Event::Started(v), now);
                }
                Event::Position {
                    id,
                    at,
                    frame,
                    seeks,
                    gain,
                    looping,
                    pass,
                    gap,
                    repeated,
                    pan,
                    rate,
                    pitch,
                    triggers,
                } => {
                    let at = match self.forward {
                        Some(_) => now,
                        None => self.clock.told(at, self.engine.config().sample_rate, now),
                    };
                    if let Some(a) = find_voice(&mut self.active, &mut self.tails, id) {
                        let (jumped, heard_at) = (a.seeks.since, a.paused_at.unwrap_or(at));
                        if a.seeks.arrive(seeks, heard_at) {
                            if let Some(since) = jumped {
                                let per_sec = f64::from(self.engine.config().sample_rate) * f64::from(rate);
                                let played = frame.saturating_sub(a.frame) as f64 / per_sec.max(1.0);
                                let wait =
                                    heard_at.saturating_duration_since(since).saturating_sub(secs(played));
                                // (A shorter one is that until the next callback.)
                                if wait > HEARD_AT_ONCE {
                                    a.leave_out_wait(wait);
                                }
                            }
                            (a.frame, a.looping, a.pass, a.gap) = (frame, looping, pass, gap);
                            (a.repeated, a.frame_at) = (repeated, Some(at));
                        }
                        (a.gain, a.pan_now, a.rate_now, a.pitch_now) = (gain, pan, rate, pitch);
                        // (See `trigger_ahead`.)
                        if !a.stopping {
                            a.triggers_told = triggers;
                        }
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
                Event::TriggerAhead { id, index, pass: _, at: frame, given_out, told } => {
                    let at = match self.forward {
                        Some(_) => now,
                        None => {
                            let then = self.clock.told(given_out, self.engine.config().sample_rate, now);
                            self.instant_of(frame, given_out, then)
                        }
                    };
                    self.trigger_ahead(id, index, told, Begin { frame, at }, now);
                }
                Event::NoStretcher(v) => {
                    let of = self.active.iter_mut().find(|a| a.voice == v);
                    let of = of.map(|a| {
                        (a.unstretched, a.stretched) = (true, false);
                        a.cue
                    });
                    if let Some(cue) = of {
                        self.tell_unstretched(cue);
                    }
                }
                Event::Finished { id, .. } => {
                    self.preview_event(&event, now);
                    if let Some(i) = self.active.iter().position(|a| a.voice == id) {
                        self.end_source(i, false, now);
                    } else {
                        self.end_tail(id);
                    }
                }
                Event::Rejected { id, .. } => {
                    self.preview_event(&event, now);
                    self.notices.push(Notice::TooManyVoices);
                    // Like a broken cue, a rejected one must not break the chain.
                    if let Some(i) = self.active.iter().position(|a| a.voice == id) {
                        let ended = self.active.remove(i).end(now);
                        self.note_in_groups(ended.cue, now);
                        self.follow_ended(&ended, now);
                        // The next item would be rejected as well.
                        if ended.next.is_some() {
                            self.playlist_over(ended.cue, now, ended.go);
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
                Event::SourceEnded(id) => {
                    self.preview_event(&event, now);
                    if let Some(i) = self.active.iter().position(|a| a.voice == id) {
                        self.end_source(i, true, now);
                    }
                }
                // (What it gives back is freed here.)
                Event::EffectsReplaced(_) | Event::TapClosed(_) => {}
                Event::EffectFrozen { target, effect, part, value } => {
                    self.effect_frozen(target, effect, part, value);
                }
                Event::Reduction { target, effect, db } => self.reduction(target, effect, db),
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
                    Event::Reduction { target, effect, db } => self.reduction(target, effect, db),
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
            self.send_late_stops(now);
            self.sync_timecode(now);
            if self.effects_behind || self.effects_settle() {
                self.sync_effects();
            }
            self.end_gone_reductions();
            if !self.mirror.late_exits.is_empty() {
                self.tend_late_exits(now);
            }
        }

        // The earliest first: after a stall several are due.
        let mut caught_up = 0;
        // Triggers that come at the same moment are all due by then, whatever the first does to what waits.
        let mut at_once = VecDeque::new();
        while let Some(t) = at_once.pop_front().or_else(|| self.next_timer(now)) {
            if t.kind == TimerKind::Trigger && at_once.is_empty() {
                let same = |other: &mut Timer| {
                    other.kind == TimerKind::Trigger && other.at == t.at && other.paused.is_none()
                };
                at_once.extend(self.timers.extract_if(.., same));
            }
            if self.forward.is_none() {
                self.repairs.note_over(&t, now);
            }
            self.end_fadings_by(t.at);
            let at = if caught_up < CATCH_UP_TIMERS { caught_up_to(t.at, now) } else { now };
            caught_up += 1;
            let outer = std::mem::replace(&mut self.goto_depth, t.depth);
            match t.kind {
                TimerKind::Fire { direct, from, followed } => {
                    self.start_chain(at, t.go, |r| {
                        r.fire(t.cue, at, t.go, direct, from).filter(|_| !followed)
                    });
                }
                TimerKind::Follow => self.trigger(t.cue, at, false, t.go),
                TimerKind::Trigger => self.trigger(t.cue, at, true, t.go),
                TimerKind::Item { step, carry } => {
                    self.next_items_from(t.cue, step, carry, t.go, None, at);
                }
            }
            self.goto_depth = outer;
            self.note_in_groups(t.cue, at);
        }
        if self.forward.is_some() {
            self.tell_orders(now);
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
            let moves = f.goes_on(faders, |voice| active.iter().find(|a| a.voice == voice));
            if !(runs && moves) {
                ended.push((f.cue, if runs { now } else { end }));
            }
            runs && moves
        });
        for (cue, at) in ended {
            self.note_in_groups(cue, at);
        }

        // Groups a cue follows whose cues are all done.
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
        if self.forward.is_none() {
            self.ways.tidy(&self.active, &self.tails);
            self.sync_taps();
            self.tell_orders(now);
            if self.repairs_wait() {
                self.tend_repairs(now);
            }
            self.tend_following(now);
        }
    }

    /// Takes the timer that is due first by `now`.
    fn next_timer(&mut self, now: Instant) -> Option<Timer> {
        let due =
            self.timers.iter().enumerate().filter(|(_, timer)| timer.paused.is_none() && timer.at <= now);
        let (i, _) = due.min_by_key(|(_, timer)| timer.at)?;
        Some(self.timers.remove(i))
    }

    /// Volume, wait and other cues with a duration that is over by `at` no longer run: what follows them then may start
    /// them again.
    fn end_fadings_by(&mut self, at: Instant) {
        let mut ended = Vec::new();
        self.fading.retain(|f| {
            let end = f.started + f.duration;
            let over = f.paused_at.is_none() && end <= at;
            if over {
                ended.push((f.cue, end));
            }
            !over
        });
        for (cue, end) in ended {
            self.note_in_groups(cue, end);
        }
    }

    /// Whether the cue is playing, waiting for its pre-wait or fading.
    fn is_running(&self, id: CueId) -> bool {
        self.active.iter().any(|a| a.cue == id)
            || self.fading.iter().any(|f| f.cue == id)
            || self.timers.iter().any(|t| t.cue == id && t.runs())
    }

    /// Running itself or (a group) anything inside it, or waiting to follow.
    fn is_running_tree(&self, id: CueId) -> bool {
        self.is_running(id) || self.group_follows.iter().any(|f| f.group == id) || self.is_running_inside(id)
    }

    /// Whether anything inside group `id` runs or is still to come by a
    /// follow timer (which may outlast the cue before it).
    fn is_running_inside(&self, id: CueId) -> bool {
        let inside = self.show.cue(id).map(Cue::descendants).unwrap_or_default();
        inside.iter().any(|d| self.is_running(*d) || self.repairs.awaits(*d))
            || self.timers.iter().any(|t| inside.contains(&t.cue) && t.kind != TimerKind::Trigger)
    }

    /// Everything of the cue (a group: of its cues) is fading out to a stop
    /// (its fade out, FADE ALL, panic, an exclusive cue): voices only, all
    /// of them stopping, nothing left to start.
    fn is_fading_out(&self, id: CueId) -> bool {
        let ids = self.with_descendants(id);
        self.only_stopping(&ids) && !self.group_follows.iter().any(|f| ids.contains(&f.group))
    }

    /// Everything of the cue (a group: of its cues) was told to end at once and is only heard for the short blend of
    /// that, or its fade to a stop is over by now, which the engine has not told yet.
    fn is_just_stopped(&self, id: CueId) -> bool {
        let ids = self.with_descendants(id);
        let now = self.forward.as_deref().map_or(self.now, VirtualEngine::now);
        let over = |a: &Active| {
            a.is_cut_off() || !a.continues && a.fade_left.is_some_and(|left| left.at(now).is_zero())
        };
        self.is_fading_out(id) && self.active.iter().all(|a| !ids.contains(&a.cue) || over(a))
    }

    /// Of the cues `ids` only voices are left, all of them on their way to a
    /// stop.
    fn only_stopping(&self, ids: &[CueId]) -> bool {
        let mut voices = self.active.iter().filter(|a| ids.contains(&a.cue)).peekable();
        voices.peek().is_some()
            // A playlist item fading out for the next one is no end.
            && voices.all(|a| a.stopping && !a.continues)
            && !self.fading.iter().any(|f| ids.contains(&f.cue))
            && !self.timers.iter().any(|t| ids.contains(&t.cue) && t.runs())
    }

    /// The cue and everything inside it (a group's cues).
    fn with_descendants(&self, id: CueId) -> Vec<CueId> {
        std::iter::once(id).chain(self.show.cue(id).map(Cue::descendants).unwrap_or_default()).collect()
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
        self.end_timecode_test();
        // Told to end from now on: a trigger one of them comes to in the short blend of that starts nothing, and a cue may
        // start one of them again at once.
        self.active.iter_mut().chain(&mut self.tails).for_each(Active::cut_off);
        self.send(|e| e.stop_all());
        self.end_ducks_of(|_| true);
    }

    /// Clears pending pre-waits and follows (STOP/FADE ALL). Busses stay where the cues that fade them have
    /// brought them.
    fn cancel_all(&mut self) {
        if self.forward.is_none() {
            self.undo.call_off();
        }
        self.loaded = None;
        self.held_effects = None;
        self.pending_moves.clear();
        self.timers.clear();
        self.end_fadings(|_| true);
        self.group_follows.clear();
        self.repairs.forget(|_, _| true);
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

    fn send(&mut self, f: impl FnOnce(&mut dyn Voices) -> Result<(), jq_engine::EngineError>) {
        let mut engine = Noted { engine: &mut self.engine, ways: &mut self.ways, now: self.now };
        let voices: &mut dyn Voices = match self.forward.as_deref_mut() {
            Some(virtual_engine) => virtual_engine,
            None => &mut engine,
        };
        if let Err(e) = f(voices) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }
}

/// The offset a sound cue plays at above its volume: its normalization,
/// plus its loudest part's level (its parts play that much below their
/// own, see [`crate::parts::pieces`]), so the show's maximum counts that part.
fn normalize_of(s: &SoundCue) -> f64 {
    s.normalize_db.unwrap_or(0.0) + s.loudest_part_db()
}

/// The stopwatch an OSC address or a command means, found as [`crate::busses::bus_named`] finds a bus.
pub(crate) fn stopwatch_named<'a>(show: &'a Show, name: &str) -> Option<&'a Stopwatch> {
    let named = show.stopwatches.iter().find(|watch| same_name(&watch.name, name));
    named.or_else(|| show.stopwatch(name))
}

/// Whether dropping `events` frees a buffer: one of a voice that is gone, which neither the cache nor another voice holds.
fn frees_buffer(events: &[Event]) -> bool {
    events.iter().any(|event| {
        matches!(event, Event::Finished { buffer, .. } | Event::Rejected { buffer, .. } if Arc::strong_count(buffer) == 1)
    })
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

/// The frame that seconds from the show or settings are at, `rate` of them in one; negative is 0.
pub(crate) fn frames_of(secs: f64, rate: f64) -> usize {
    (secs.clamp(0.0, MAX_SECS) * rate).round() as usize
}

/// The time `frames` of the engine take at `rate` a second.
pub(crate) fn time_of(frames: u32, rate: u32) -> Duration {
    Duration::from_secs_f64(f64::from(frames) / f64::from(rate.max(1)))
}
