//! Show thread: owns the session, takes requests from the UI and pushes
//! state to it through an [`EventSink`]. The UI never holds show state of its
//! own; if it hangs, playback and fades go on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use jq_core::command::{self, Command, Done};
use jq_core::keys::ControlAction;
use jq_core::{
    Action, InputPatches, LevelMeter, LocalSettings, LtcOut, MeterOf, NewShowOptions, Notice, OutputMatrix,
    PeakCache, SaveAsOptions, SelectionMode, Startup, State,
};
use jq_show::{Cue, CueId, LevelChanges, LevelLimits, MediaPlace, ShowFile, SoundCue, Vamp};

use jq_audio::ProgramInfo;
use jq_core::error::{AppError, Error};

use crate::channel::Backend;
use crate::displays::{DisplayFeed, Displays};
use crate::language::{self, LanguageInfo};
use crate::library;
use crate::new_show;
use crate::recent::RecentShows;
use crate::redundancy::{self, Redundancy, RedundancyState, Stage, gate};
use crate::remote::{Hub, Remote};
use crate::save_as::Prepared;
use crate::session::bringing::{Answer, Brings, Write};
use crate::session::working::Finished;
use crate::session::{
    Brought, EditOp, ImportState, InputDevices, InputOpener, InputStates, LearnTarget, OpenWorking, Session,
    ShowView, UsedMedia, WorkingDone, WorkingEnd, WorkingEvent, WorkingId, WorkingRequest,
};
use crate::writer::{Key, Writer};

/// 20 times a second while the state changes by itself (cues run, a stopwatch):
/// smooth enough for times (to a tenth). Every changed state makes the program
/// render its whole window (some 10 ms of work) and the remote pages theirs, so
/// it is not raised for smooth bars: the state says how fast each bar moves
/// (`progress_per_sec`), and the program moves them on between two states
/// without rendering. What an operator's request changed is sent at once
/// ([`from_operator`]), so the program never steps on from a playhead it has
/// moved itself (a held arrow key repeats faster than this).
const STATE_INTERVAL: Duration = Duration::from_millis(50);
/// Longest wait for a request between ticks while cues run or wait: engine
/// events and timers (follow-ons, pre-waits) are handled this precisely.
const POLL: Duration = Duration::from_millis(2);
/// The same while nothing runs but the state still changes by itself (a
/// stopwatch runs, files are being armed).
const LIVELY_POLL: Duration = STATE_INTERVAL;
/// The same while nothing runs at all. A request (GO) still wakes the
/// thread at once; only background results (lengths read, copies, changed
/// files) wait up to this long.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// How often the background work on media files is collected
/// ([`Session::media_tick`]) and the audio devices are looked at.
const MEDIA_INTERVAL: Duration = IDLE_POLL;
/// How often the autosave looks for edits; it waits for a quiet second
/// after the last one anyway.
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(1);
/// Requests handled before the next tick at most.
const MAX_BATCH: usize = 256;
/// Shortest time between two "internal error" notices: a bug hit on every
/// tick would otherwise send hundreds a second.
const INTERNAL_ERROR_INTERVAL: Duration = Duration::from_secs(5);
/// Longest wait of another show for a save of the open one.
const REPLACE_WAIT: Duration = Duration::from_secs(5);
/// Longest wait of [`Request::CloseCheck`] for a save; the program waits for its answer only 2 s.
const CLOSE_WAIT: Duration = Duration::from_secs(1);
/// Longest wait for the settings file to be written before it is read again, once a show was closed.
const GENERAL_FLUSH: Duration = Duration::from_secs(1);
/// Machine settings, in the app's config folder.
const SETTINGS_FILE: &str = "settings.json";

/// What the show thread tells the frontend. Called on the show thread: an
/// implementation hands the event on and must never block. The web remote is
/// fed apart from it (`Services::hub`).
pub trait EventSink: Send + 'static {
    /// The show view with its revision.
    fn show(&self, event: ShowEvent);
    /// The working copy ([`Request::OpenWorking`]) as it is now, with the show around it, or that it is over. An
    /// implementation that passes on only the newest keeps one for each [`WorkingEvent::id`].
    fn working(&self, event: WorkingEvent);
    /// The runtime state: playhead, running cues, imports.
    fn state(&self, state: &RuntimeState);
    /// The peaks of the busses, apart from the state: only of those with news, and no more often than the engine
    /// reports. One that comes to rest gets a 0 at last, so an implementation that passes on only the newest keeps the
    /// maximum of each bus and lets that 0 follow it.
    fn meters(&self, meters: Vec<LevelMeter>);
    /// A notice for the main window.
    fn notice(&self, notice: Notice);
    /// A MIDI control pressed for an action on the selected cue, which only the
    /// frontend knows: it carries the action out as it does for a key.
    fn control(&self, action: ControlAction);
    /// An OSC message about the selected cues, which only the frontend knows: it sends it back with them
    /// ([`Request::OscOnSelected`]).
    fn osc_on_selected(&self, message: jq_core::osc::Message);
    /// The language changed.
    fn language(&self, info: &LanguageInfo);
}

/// What the show thread shares with the rest of the program; made before it
/// starts.
pub struct Services {
    /// The machine's settings file ([`settings_file`]).
    pub settings_file: PathBuf,
    pub peaks: Arc<PeakCache>,
    pub writer: Writer,
    pub libraries: library::Shared,
    /// The shows opened last.
    pub recent: Arc<RecentShows>,
    /// The web remote's feeds.
    pub hub: Hub,
    /// Opens the audio inputs of live cues.
    pub inputs: Arc<dyn InputOpener>,
    /// Takes what the displays of effects show ([`Request::WatchEffects`]).
    pub displays: DisplayFeed,
    /// The connection to a second computer with the same show.
    pub redundancy: redundancy::Services,
}

/// The machine's settings file in the app's config folder (`.` without one).
pub fn settings_file(config_dir: Option<&Path>) -> PathBuf {
    config_dir.unwrap_or(Path::new(".")).join(SETTINGS_FILE)
}

/// The show thread's way out: the frontend and the shared services.
struct Out<S> {
    sink: S,
    services: Services,
    /// The state last sent; an unchanged one (a quiet show) is not sent again, so the UI does not render 20 times a
    /// second for nothing. A reloaded UI gets the state with `Request::View`.
    sent_state: RefCell<Option<RuntimeState>>,
    /// How this computer and a second one stand, as of the last tick.
    redundancy: RefCell<Arc<RedundancyState>>,
    /// The settings while no show is open; `None` with one, which has them, and until they are asked for after it
    /// ([`general_settings`]).
    general: RefCell<Option<LocalSettings>>,
    /// The working copy the frontend has.
    sent_working: Cell<Option<WorkingId>>,
    /// The show around it has changed since it was sent.
    working_due: Cell<bool>,
    /// [`WorkingEvent::revision`] of the last one.
    working_revision: Cell<u64>,
}

/// Where a request's answer goes: for one that changes the show the revision of the view that shows the change
/// ([`ShowEvent::revision`]).
pub type Reply<T = u64> = Sender<Result<T, Error>>;

pub enum Request {
    Open(PathBuf, Reply),
    /// Creates a show and opens it; `options` are remembered for the next one.
    New {
        name: String,
        options: Box<NewShowOptions>,
        reply: Reply,
    },
    /// Closes the show: none is open until the next [`Request::Open`] or [`Request::New`], also not on the next start.
    CloseShow(Reply),
    /// Answered once the show is on disk; the show thread goes on meanwhile.
    /// Refused if somebody else has written the show file since.
    Save(Reply),
    /// The same, also over what somebody else has written.
    SaveOver(Reply),
    /// Saves the show into a file of its own beside its present one, where it goes on.
    SaveCopy(PathBuf, Reply),
    /// A save has come to its end: wakes the show thread to take it (see
    /// `Session::collect_saves`).
    SaveDone,
    View(Reply<ShowEvent>),
    /// How a cue sounds in a remote device's preview (`remote/render.rs`),
    /// and whether cues run.
    RemotePreview(CueId, Reply<(jq_core::PreviewSound, bool)>),
    Action(Action),
    /// An action on several cues at once (`Session::act_all`), no reply.
    Actions(Vec<Action>),
    /// A control with values (a load at a time, a stopwatch), as OSC sends them (no reply).
    Control(jq_core::Control),
    Edit(Box<EditOp>, Reply),
    /// An edit in a run of them under this id (a number field stepped several
    /// times in a row), which one undo takes back (see `Session::edit_in_run`).
    EditInRun(Box<EditOp>, u64, Reply),
    /// A cue still being edited; running cues follow it (no reply).
    LiveCue(Box<Cue>),
    /// Preview of a sound cue from a position to an end (seconds in cue time, default: the cue's end; no reply).
    PreviewAt(CueId, f64, Option<f64>),
    /// Like [`Request::PreviewAt`], but plays a draft of the sound cue (as the waveform dialog has it before "Done":
    /// its parts, start, end, level, …) in place of the show's; the times count in the draft's cue time (no
    /// reply; see [`jq_core::Runner::preview_draft`]).
    PreviewDraft(CueId, Box<SoundCue>, f64, Option<f64>),
    /// Plays the loop point of a vamp of a draft of the sound cue: the seconds given (cue time) before the vamp's end,
    /// the jump back and as long from its start (no reply; see [`jq_core::Runner::preview_vamp`]).
    PreviewVamp(CueId, Box<SoundCue>, Vamp, f64),
    /// Opens the own cue of a trigger for editing apart from the show, or makes one ([`OpenWorking`]).
    /// Answered with what is sent of it as well ([`EventSink::working`]); `None` if no cue was made. Without `make` also
    /// in show mode, where it cannot be edited.
    OpenWorking(Box<OpenWorking>, Reply<Option<WorkingEvent>>),
    /// Something for the working copy with this id and nothing else.
    Working(WorkingId, WorkingRequest),
    /// Replaces a cue as [`EditOp::UpdateCue`] does, with what its draft brings along ([`Brought`]), as one undo step.
    /// Answered once its files are copied into the media folder; if one cannot be, nothing is changed.
    UpdateCue(Box<Cue>, Box<Brought>, Reply),
    /// The files for [`Request::UpdateCue`] of this cue need not be copied any more: nothing is changed and none of them
    /// stays (no reply; the update is refused).
    StopUpdate(CueId),
    /// The dialog with a draft of this cue has closed, whether or not the draft has come into the show. Until then the
    /// clean-up of the media folder leaves the files of the own cues it was given ([`WorkingDone::Draft`]) alone (no reply).
    DraftOver(CueId),
    /// They are all copied, or one could not be: wakes the show thread to go on with it.
    FilesBrought,
    SetKeepAwake(bool, Reply),
    SetShowMode(bool, Reply),
    Rename(String, Reply),
    /// The media folder and the stored paths to copy for "save as"
    /// (see `Session::save_as_plan`).
    SaveAsPlan(Reply<(MediaPlace, Vec<String>)>),
    /// Goes on as a new show (see `Session::save_as`), prepared as
    /// `options` say, which are remembered for the next time.
    SaveAs {
        prepared: Prepared,
        options: SaveAsOptions,
        reply: Reply,
    },
    /// Restore (`true`) or discard the autosave found on opening.
    Recover(bool, Reply),
    /// Leaving without saving: delete the autosave. Answered once it is gone.
    DiscardAutosave(Reply<()>),
    /// Before the program ends: answered once the MIDI cues fired so far are
    /// sent (dropped without a show or a working output).
    FlushMidi(Reply<()>),
    /// A message from the MIDI input.
    Midi(Vec<u8>),
    /// The messages of a packet from an OSC listener, and what counts it among those that wait
    /// (`MAX_WAITING_PACKETS` in `session/control.rs`).
    Osc(Vec<jq_core::osc::Message>, Arc<()>),
    /// OSC of this program itself came in at a port of its own; told once per port that is opened.
    OscFromSelf,
    /// An OSC message about the selected cues, as [`EventSink::osc_on_selected`] gave it, with them.
    OscOnSelected(jq_core::osc::Message, Vec<CueId>),
    /// What was typed into the command line, with the selected cues. Answered with what came of it.
    Command(Box<Command>, Vec<CueId>, Reply<Result<Done, command::Problem>>),
    /// The show opened at startup has run for a while, so it did not crash
    /// the app.
    StartupSurvived,
    MidiLearn(Option<LearnTarget>, Reply),
    /// Refused with [`AppError::AudioDeviceBusy`], and nothing is set, if the
    /// audio device has to be opened again for it while cues run.
    SetSettings(Box<LocalSettings>, Reply),
    /// The same, but stops all cues first where that would be refused.
    StopAndSetSettings(Box<LocalSettings>, Reply),
    /// The settings that belong to no show, as [`ShowEvent::settings`] gave them, changed while none was open. If one is
    /// by now, it gets them, and keeps what is its own.
    SetGeneralSettings(Box<LocalSettings>, Reply),
    SetAudioDir(Option<PathBuf>, Reply),
    SetMediaDir(PathBuf, Reply),
    SetLayout(Option<serde_json::Value>, Reply),
    /// Lets this output matrix be heard instead of the settings', without setting it; `None`: theirs again.
    HearMatrix(Option<Box<OutputMatrix>>),
    /// Lets previews be heard at this level (dB) instead of the settings', without setting it; `None`: at theirs again.
    HearPreviewLevel(Option<f64>),
    /// Takes these inputs in instead of the settings', all of them and with their meters, without setting them; `None`:
    /// the settings' again.
    HearInputs(Option<InputPatches>),
    /// Sends timecode from 01:00:00:00 on at this output to try it, until it is `None`, a cue sends some or all is stopped;
    /// while one does, nothing happens. [`jq_core::State::timecode`] has it, as that of no cue.
    TestTimecode(Option<LtcOut>),
    /// The input devices of an audio host (`None`: the system's default one), also without a show. Listed on a thread
    /// of its own, which may take seconds.
    ListInputs(Option<String>, Reply<InputDevices>),
    /// The programs whose sound an input can take, in the same way; `None` where the system cannot do that.
    ListPrograms(Reply<Option<Vec<ProgramInfo>>>),
    /// Shows what goes through these effects ([`MeterOf::CueEffect`], [`MeterOf::BusEffect`]) and no others, until
    /// another such request, also in another show and on another device ([`Services::displays`]).
    WatchEffects(Vec<MeterOf>),
    SetSelectionMode(SelectionMode, Reply),
    RescanMedia(Reply),
    /// Which cues new level limits would change; changes nothing.
    CheckLevelLimits(LevelLimits, Reply<LevelChanges>),
    /// What closing the window would interrupt; `None` without a show.
    CloseCheck(Sender<Option<CloseCheck>>),
    /// The media folder and the stored paths the show may still need
    /// (see `Session::used_media`), for tidying up the media folder.
    UsedMedia(Reply<UsedMedia>),
    /// Something about the second computer with the same show, also without a show.
    Redundancy(redundancy::Call, Reply<()>),
    /// The connection to it has news: wakes the show thread to take them.
    LinkNews,
    /// Before the program ends: answered once the second computer knows of it, or cannot be told.
    FinishLink(Reply<()>),
    /// Ends the show thread with all it owns. It has a way into its own queue and never ends by itself: the program needs
    /// it as long as it runs, but of the tests each would leave one behind, with its file watcher and D-Bus connections.
    #[cfg(test)]
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct CloseCheck {
    pub show_mode: bool,
    /// Show mode is locked in the show (`Show::show_mode_locked`).
    pub show_mode_locked: bool,
    pub dirty: bool,
    /// Running cues plus cues waiting for their pre-wait.
    pub running: usize,
    /// Files still being copied into the media folder; closing stops them.
    pub imports: usize,
    /// This backup has taken over, and the primary has not got all changes of the show.
    pub other_lacks_changes: bool,
}

/// The runner's state and what else changes by itself; sent whenever it changed, up to 20 times a second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeState {
    pub run: State,
    /// GO on the playhead cue starts without disk access.
    pub playhead_armed: bool,
    /// Files being copied into the media folder.
    pub imports: Vec<ImportState>,
    /// A search for missing files (relink) is under way.
    pub searching: bool,
    /// A remote device's preview is refused now, as cues run (`Session::preview_busy`).
    pub preview_busy: bool,
    /// How much of the cues that can be started directly is in memory.
    pub preload: jq_core::PreloadState,
    /// How the live inputs in use are doing, and those tried ([`Request::HearInputs`]). Only for the program.
    pub inputs: Arc<InputStates>,
    /// How this computer and a second one stand. All there is while no show is open.
    pub redundancy: Arc<RedundancyState>,
}

/// The show view with its number, so a window can tell which of two views is
/// newer and a caller can wait for the view its command caused.
#[derive(Clone, Debug)]
pub struct ShowEvent {
    pub revision: u64,
    /// `None` while no show is open.
    pub view: Option<Box<ShowView>>,
    /// While no show is open: this computer's settings, without what belongs to a show. (What is about a second computer
    /// is in the state.)
    pub settings: Option<Box<LocalSettings>>,
}

/// `writes`: the notices of the [`Writer`] (failed background writes);
/// `remote`: makes the remote server's controller, given the way into this
/// thread's queue.
pub fn spawn(
    sink: impl EventSink,
    services: Services,
    writes: Receiver<Notice>,
    remote: impl FnOnce(Backend) -> Remote + Send + 'static,
) -> Sender<Request> {
    let (tx, rx) = mpsc::channel();
    let midi_tx = tx.clone();
    std::thread::Builder::new()
        .name("jq-show".into())
        .spawn(move || {
            let remote = remote(Backend::new(midi_tx.clone()));
            run(
                Out {
                    sink,
                    services,
                    sent_state: RefCell::default(),
                    redundancy: RefCell::default(),
                    general: RefCell::default(),
                    sent_working: Cell::default(),
                    working_due: Cell::default(),
                    working_revision: Cell::default(),
                },
                rx,
                midi_tx,
                writes,
                remote,
            )
        })
        .expect("spawn show thread");
    tx
}

fn run<S: EventSink>(
    out: Out<S>,
    rx: Receiver<Request>,
    midi_tx: Sender<Request>,
    writes: Receiver<Notice>,
    mut remote: Remote,
) {
    let mut session: Option<Session> = None;
    // Runs without a show too (pages stay connected while another opens),
    // as the machine's settings say until a show brings its own.
    let mut startup_notices = Vec::new();
    let general = LocalSettings::load_general(&out.services.settings_file).unwrap_or_default();
    remote.apply(&general.remote, &mut startup_notices);
    for n in startup_notices {
        out.sink.notice(n);
    }
    let mut redundancy = Redundancy::new(
        out.services.redundancy.clone(),
        out.services.writer.clone(),
        out.services.settings_file.clone(),
        general.redundancy.clone(),
        out.services.peaks.clone(),
        out.services.recent.clone(),
        midi_tx.clone(),
    );
    out.general.replace(Some(general));
    redundancy.follow_this_thread();
    let mut last_state = Instant::now();
    // A tick looked at the show but its state was not due yet. The next
    // state must not wait for an idle poll: the last change before the show
    // falls quiet (a fade reaching silence, the cue leaving the list) would
    // stand for up to `IDLE_POLL`.
    let mut state_pending = false;
    let mut last_meters = Instant::now();
    // The effects looked at, and what works out what they show.
    let (mut watched, mut displays) = (Vec::new(), Displays::new(out.services.displays.clone()));
    let (mut media, mut autosave) = (Every::new(MEDIA_INTERVAL), Every::new(AUTOSAVE_INTERVAL));
    let mut internal_errors = Every::new(INTERNAL_ERROR_INTERVAL);
    // Requests waiting for a save to end, and since when.
    let mut waiting: VecDeque<(Request, Instant)> = VecDeque::new();
    loop {
        let wait = match session.as_ref() {
            Some(s) if !s.runner.is_quiet() => POLL,
            // A meter still up waits for its end.
            Some(s) if s.runner.is_lively() || s.runner.is_metering() || s.is_opening_inputs() => LIVELY_POLL,
            // The other computer sees how regularly this one looks.
            _ if redundancy.is_active() => LIVELY_POLL,
            _ => IDLE_POLL,
        };
        let wait = match state_pending {
            true => wait.min(STATE_INTERVAL.saturating_sub(last_state.elapsed())),
            false => wait,
        };
        let first = match rx.recv_timeout(wait) {
            Ok(r) => Some(r),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Everything queued meanwhile, e.g. a burst of MIDI from a fader, so
        // a GO behind it does not wait for a tick per message.
        let requests: Vec<Request> = first.into_iter().chain(rx.try_iter().take(MAX_BATCH)).collect();
        let operated = requests.iter().any(from_operator);
        let mut notices = Vec::new();
        // A bug in one request must not take the running show down.
        let mut failed = false;
        if redundancy.is_active() && !requests.is_empty() {
            let mut host = ShowHost { out: &out, midi_tx: &midi_tx };
            let mut stage = Stage { session: &mut session, host: &mut host, notices: &mut notices };
            failed |= catch_unwind(AssertUnwindSafe(|| redundancy.catch_up(&mut stage))).is_err();
        }
        let mut handle = |session: &mut Option<Session>, r| {
            let handled = catch_unwind(AssertUnwindSafe(|| {
                handle(&out, session, r, &midi_tx, &mut redundancy, &mut notices)
            }));
            failed |= handled.is_err();
        };
        let now = Instant::now();
        for r in requests {
            if let Request::WatchEffects(of) = r {
                displays.watch(of.clone());
                watched = of;
                continue;
            }
            #[cfg(test)]
            if matches!(r, Request::End) {
                return;
            }
            // Those that may have to wait keep their order.
            let behind = may_wait(&r) && !waiting.is_empty();
            if behind || must_wait(session.as_ref(), &r, Duration::ZERO) {
                waiting.push_back((r, now));
            } else {
                handle(&mut session, r);
            }
        }
        if session.as_ref().is_some_and(Session::is_saving) {
            handle(&mut session, Request::SaveDone);
        }
        if session.as_ref().is_some_and(Session::is_bringing) {
            handle(&mut session, Request::FilesBrought);
        }
        while let Some((r, _)) =
            waiting.pop_front_if(|(r, since)| !must_wait(session.as_ref(), r, now.duration_since(*since)))
        {
            handle(&mut session, r);
        }
        // What a request changed before it failed is shown: the program must
        // not go on with a view of something else.
        let mut view_changed = failed;
        let ticked = catch_unwind(AssertUnwindSafe(|| {
            if let Some(s) = session.as_ref() {
                remote.apply(&s.settings().remote, &mut notices);
            } else if let Some(general) = out.general.borrow().as_ref() {
                remote.apply(&general.remote, &mut notices);
            }
            let mut host = ShowHost { out: &out, midi_tx: &midi_tx };
            view_changed |=
                redundancy.poll(&mut Stage { session: &mut session, host: &mut host, notices: &mut notices });
            let leads = redundancy.phase().leads();
            state_pending = false;
            if let Some(s) = session.as_mut() {
                let now = Instant::now();
                s.runner.watch_effects(&watched);
                s.runner.tick(now);
                s.runner.take_taps().into_iter().for_each(|tap| displays.tap(tap));
                view_changed |= s.input_tick(now, &mut notices);
                // (The primary's show already does.)
                view_changed |= leads && s.follow_presets(&mut notices);
                redundancy.tell(Some(s));
                out.redundancy.replace(redundancy.state(Some(s)).clone());
                let since = now.saturating_duration_since(last_meters);
                if s.runner.has_meters() && since >= s.runner.report_interval() {
                    last_meters = now;
                    out.sink.meters(s.runner.take_meters());
                }
                if autosave.due(now) {
                    s.autosave_tick(now);
                }
                s.update_busy();
                if media.due(now) {
                    view_changed |= s.media_tick(&mut notices);
                    view_changed |= s.audio_tick(&mut notices);
                    view_changed |= s.midi_tick(&mut notices);
                }
                notices.extend(s.runner.take_notices());
                state_pending = !operated && now.duration_since(last_state) < STATE_INTERVAL;
                if !state_pending {
                    last_state = now;
                    let state = runtime_state(&out, s, now);
                    if out.sent_state.borrow().as_ref() != Some(&state) {
                        emit_state(&out, s, state);
                    }
                }
            } else {
                redundancy.tell(None);
                let state = redundancy.state(None).clone();
                if *out.redundancy.borrow() != state {
                    out.redundancy.replace(state.clone());
                    out.sink.state(&RuntimeState { redundancy: state, ..RuntimeState::default() });
                    out.sent_state.replace(None);
                }
            }
            if view_changed {
                publish(&out, &session);
            }
            if out.working_due.get()
                || session.as_ref().and_then(Session::working_id) != out.sent_working.get()
            {
                publish_working(&out, &mut session);
            }
        }));
        failed |= ticked.is_err();
        notices.extend(writes.try_iter());
        if failed && internal_errors.due(Instant::now()) {
            notices.push(Notice::InternalError);
        }
        for n in notices {
            out.sink.notice(n);
        }
    }
}

/// A request by which an operator changes what runs, the show or its mode (the program, a remote device, MIDI, OSC):
/// the state it leaves is sent as soon as it has been handled, not at the next [`STATE_INTERVAL`].
fn from_operator(request: &Request) -> bool {
    matches!(
        request,
        Request::Action(_)
            | Request::Actions(_)
            | Request::Control(_)
            | Request::Edit(..)
            | Request::EditInRun(..)
            | Request::LiveCue(_)
            | Request::PreviewAt(..)
            | Request::PreviewDraft(..)
            | Request::PreviewVamp(..)
            | Request::Working(..)
            | Request::UpdateCue(..)
            | Request::Midi(_)
            | Request::Osc(..)
            | Request::OscFromSelf
            | Request::OscOnSelected(..)
            | Request::Command(..)
            | Request::SetShowMode(..)
            | Request::StopAndSetSettings(..)
            | Request::Redundancy(..)
    )
}

/// A request that a save under way may hold up (see [`must_wait`]).
fn may_wait(request: &Request) -> bool {
    matches!(
        request,
        Request::Open(..)
            | Request::New { .. }
            | Request::CloseShow(_)
            | Request::CloseCheck(_)
            | Request::Save(_)
            | Request::SaveOver(_)
            | Request::SaveCopy(..)
            | Request::SaveAs { .. }
    )
}

/// Whether `request`, here for `waited`, waits for a save under way: what replaces the show needs its files as saved,
/// and closing asks about unsaved changes only if they are not about to be saved. Neither waits forever for a disk that
/// does not respond. While "save as" is under way, the next save waits for where to go.
fn must_wait(session: Option<&Session>, request: &Request, waited: Duration) -> bool {
    let Some(s) = session else { return false };
    match request {
        Request::Open(..) | Request::New { .. } | Request::CloseShow(_) => {
            s.is_saving() && waited < REPLACE_WAIT
        }
        Request::CloseCheck(_) => s.is_saving() && waited < CLOSE_WAIT,
        Request::Save(_) | Request::SaveOver(_) | Request::SaveCopy(..) | Request::SaveAs { .. } => {
            s.is_moving()
        }
        _ => false,
    }
}

/// Lets a periodic job of the show thread run at most every `interval`.
struct Every {
    interval: Duration,
    last: Option<Instant>,
}

impl Every {
    fn new(interval: Duration) -> Self {
        Self { interval, last: None }
    }

    /// True (and restarts the interval) once it has passed.
    fn due(&mut self, now: Instant) -> bool {
        let due = self.last.is_none_or(|last| now.saturating_duration_since(last) >= self.interval);
        if due {
            self.last = Some(now);
        }
        due
    }
}

fn handle<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    request: Request,
    midi_tx: &Sender<Request>,
    redundancy: &mut Redundancy,
    notices: &mut Vec<Notice>,
) {
    let request = match (request, session.as_ref()) {
        (Request::SetGeneralSettings(settings, reply), Some(session)) => {
            Request::SetSettings(Box::new(settings.for_show_of(session.settings())), reply)
        }
        (request, _) => request,
    };
    let mut host = ShowHost { out, midi_tx };
    let mut stage = Stage { session, host: &mut host, notices };
    let Some(request) = gate::admit(request, redundancy, &mut stage) else { return };
    match request {
        Request::Open(path, reply) => {
            // A show opens ready to run; a new one ready to fill.
            let result = ShowFile::load(&path).map_err(Error::from).map(|mut file| {
                file.media_at = redundancy.media_of(&file);
                replace(out, session, file, true, midi_tx, notices);
            });
            let _ = reply.send(result.map(|()| publish(out, session)));
        }
        Request::New { name, options, reply } => {
            let result = new_show::create(&name, &options).map(|file| {
                replace(out, session, file, false, midi_tx, notices);
                if let Some(s) = session.as_mut() {
                    s.remember_new_show(*options);
                }
            });
            let _ = reply.send(result.map(|()| publish(out, session)));
        }
        Request::CloseShow(reply) => {
            finish_saves(out, session, notices);
            // The UI asked before, as for another show (see [`replace`]).
            if let Some(mut closed) = session.take() {
                end_show(out, &mut closed);
                closed.discard_autosave(None);
                closed.forget_path();
            }
            let _ = reply.send(Ok(publish(out, session)));
        }
        Request::Save(reply) => match session.as_mut() {
            Some(s) => s.save(false, reply),
            None => drop(reply.send(Err(no_show()))),
        },
        Request::SaveOver(reply) => match session.as_mut() {
            Some(s) => s.save(true, reply),
            None => drop(reply.send(Err(no_show()))),
        },
        Request::SaveCopy(path, reply) => match session.as_mut() {
            Some(s) => s.save_copy(path, reply),
            None => drop(reply.send(Err(no_show()))),
        },
        Request::SaveDone => finish_saves(out, session, notices),
        Request::View(reply) => {
            // The UI asks on start (also after a reload), the state comes with it.
            if let Some(s) = session {
                let state = runtime_state(out, s, Instant::now());
                out.sink.state(&state);
                out.services.hub.state_anew(&state, s.show());
                out.sent_state.replace(Some(state));
            }
            // Numbered like the last `show` event: a window takes whichever of the two is newer.
            let _ = reply.send(Ok(show_event(out, revision(), session)));
        }
        Request::Action(action) => {
            if let Some(s) = session.as_mut() {
                s.act(action, Instant::now());
            }
        }
        Request::Actions(actions) => {
            if let Some(s) = session.as_mut() {
                s.act_all(actions, Instant::now());
            }
        }
        Request::Control(control) => {
            if let Some(s) = session.as_mut() {
                s.control(control, Instant::now());
            }
        }
        Request::Edit(op, reply) => {
            let devices = concerns_devices(&op);
            answer_to(out, session, reply, devices, |s| s.edit(*op, notices));
        }
        Request::EditInRun(op, run, reply) => {
            let devices = concerns_devices(&op);
            answer_to(out, session, reply, devices, |s| s.edit_in_run(*op, run, notices));
        }
        Request::LiveCue(cue) => {
            if let Some(s) = session.as_mut() {
                s.live_cue(*cue);
            }
        }
        Request::PreviewAt(cue, at, until) => {
            if let Some(s) = session.as_mut() {
                s.runner.preview_at(cue, at, until);
            }
        }
        Request::PreviewDraft(cue, draft, at, until) => {
            if let Some(s) = session.as_mut() {
                s.runner.preview_draft(cue, *draft, at, until);
            }
        }
        Request::PreviewVamp(cue, draft, vamp, lead) => {
            if let Some(s) = session.as_mut() {
                s.runner.preview_vamp(cue, *draft, vamp, lead);
            }
        }
        Request::OpenWorking(open, reply) => {
            let opened = session.as_mut().ok_or_else(no_show).and_then(|s| s.open_working(*open, notices));
            let shown = opened.map(|opened| opened.and_then(|_| publish_working(out, session)));
            let _ = reply.send(shown);
        }
        Request::Working(id, request) => working(out, session, id, request, notices),
        Request::UpdateCue(cue, brought, reply) => {
            bring(out, session, Write::Cue(cue), *brought, Answer::Show(reply), notices);
        }
        Request::StopUpdate(id) => {
            if let Some(s) = session.as_mut() {
                s.stop_bringing(id);
            }
        }
        Request::DraftOver(id) => {
            if let Some(s) = session.as_mut() {
                s.draft_over(id);
            }
        }
        Request::FilesBrought => {
            let refused = (!redundancy.phase().leads()).then(|| redundancy.refusal());
            let brings = session.as_mut().and_then(|s| s.collect_brought(refused, notices));
            finish_bringing(out, session, brings);
        }
        Request::SetKeepAwake(enabled, reply) => {
            answer(out, session, reply, |s| s.set_keep_awake(enabled, notices));
        }
        Request::Midi(message) => {
            let mut for_ui = Vec::new();
            if let Some(s) = session.as_mut()
                && s.handle_midi(&message, notices, &mut for_ui)
            {
                publish(out, session);
            }
            for action in for_ui {
                out.sink.control(action);
            }
        }
        Request::Osc(messages, _waiting) => {
            let mut for_ui = Vec::new();
            if let Some(s) = session.as_mut()
                && s.handle_osc(messages, notices, &mut for_ui)
            {
                publish(out, session);
            }
            for message in for_ui {
                out.sink.osc_on_selected(message);
            }
        }
        Request::OscFromSelf => notices.push(Notice::OscFromSelf),
        Request::OscOnSelected(message, cues) => {
            if let Some(s) = session.as_mut()
                && s.osc_message(message, Some(&cues), notices, &mut Vec::new())
            {
                publish(out, session);
            }
        }
        Request::Command(command, cues, reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    let (changed, mut result) = s.command(&command, &cues, notices);
                    if changed {
                        let revision = publish(out, session);
                        if let Ok(Ok(done)) = &mut result {
                            done.revision = revision;
                        }
                    }
                    result
                }
                None => Err(no_show()),
            };
            let _ = reply.send(result);
        }
        Request::MidiLearn(action, reply) => {
            answer(out, session, reply, |s| s.midi_learn(action));
        }
        Request::Recover(apply, reply) => {
            answer(out, session, reply, |s| {
                s.recover(apply, notices);
                Ok(())
            });
        }
        Request::DiscardAutosave(reply) => match session.as_ref() {
            Some(s) => s.discard_autosave(Some(reply)),
            None => drop(reply.send(Ok(()))),
        },
        Request::FlushMidi(reply) => {
            if let Some(s) = session {
                s.flush_midi(reply);
            }
        }
        Request::StartupSurvived => {
            let path = out.services.settings_file.clone();
            out.services.writer.submit(Some(Key::new(path.clone(), "startup")), move || {
                Startup::set_pending(&path, false)
                    .map_err(|e| Notice::SettingsNotSaved { error: e.to_string().into() })
            });
        }
        Request::Rename(name, reply) => {
            answer(out, session, reply, |s| s.rename(&name));
        }
        Request::RemotePreview(id, reply) => {
            let _ = reply.send(session.as_ref().ok_or_else(no_show).and_then(|s| s.remote_preview(id)));
        }
        Request::SaveAsPlan(reply) => {
            let _ = reply.send(session.as_ref().ok_or_else(no_show).and_then(Session::save_as_plan));
        }
        Request::SaveAs { prepared, options, reply } => match session.as_mut() {
            Some(s) => s.save_as(prepared, options, reply),
            None => {
                prepared.undo();
                let _ = reply.send(Err(no_show()));
            }
        },
        Request::SetShowMode(enabled, reply) => {
            answer(out, session, reply, |s| s.set_show_mode(enabled, notices));
        }
        Request::CloseCheck(reply) => {
            let _ = reply.send(session.as_ref().map(|s| {
                let other_lacks_changes = redundancy.other_lacks_changes(s);
                let check = s.close_check(Instant::now());
                // What is unsaved in a copy is the other computer's to save, as long as it leads.
                let dirty = check.dirty && (redundancy.phase().leads() || !s.is_copy());
                CloseCheck { other_lacks_changes, dirty, ..check }
            }));
        }
        Request::UsedMedia(reply) => {
            let _ = reply.send(session.as_ref().ok_or_else(no_show).and_then(Session::used_media));
        }
        Request::SetSettings(settings, reply) => {
            set_settings(out, session, *settings, false, &reply, notices);
        }
        Request::StopAndSetSettings(settings, reply) => {
            set_settings(out, session, *settings, true, &reply, notices);
        }
        // (No show is open: see above.)
        Request::SetGeneralSettings(settings, reply) => {
            let language = settings.language.clone();
            let result = in_language(out, &language, || {
                set_general_settings(out, *settings)?;
                Ok(publish(out, session))
            });
            let _ = reply.send(result);
        }
        Request::SetAudioDir(dir, reply) => {
            answer(out, session, reply, |s| {
                s.set_audio_dir(dir);
                Ok(())
            });
        }
        Request::SetMediaDir(dir, reply) => {
            answer(out, session, reply, |s| {
                s.set_media_dir(dir)?;
                redundancy.note_folder(s);
                Ok(())
            });
        }
        Request::SetLayout(layout, reply) => {
            answer(out, session, reply, |s| {
                s.set_layout(layout);
                Ok(())
            });
        }
        Request::HearMatrix(matrix) => {
            if let Some(s) = session.as_mut() {
                s.hear_matrix(matrix.map(|matrix| *matrix));
            }
        }
        Request::HearPreviewLevel(db) => {
            if let Some(s) = session.as_mut() {
                s.hear_preview_level(db);
            }
        }
        Request::HearInputs(inputs) => {
            if let Some(s) = session.as_mut() {
                s.hear_inputs(inputs);
            }
        }
        Request::TestTimecode(to) => {
            if let Some(s) = session.as_mut() {
                s.test_timecode(to, Instant::now());
            }
        }
        Request::ListInputs(host, reply) => {
            let inputs = out.services.inputs.clone();
            // (Without a thread the reply is dropped, which tells the caller.)
            let _ = std::thread::Builder::new().name("jq-list-inputs".into()).spawn(move || {
                let _ = reply.send(inputs.list(host.as_deref()));
            });
        }
        Request::ListPrograms(reply) => {
            let inputs = out.services.inputs.clone();
            let _ = std::thread::Builder::new().name("jq-list-programs".into()).spawn(move || {
                let _ = reply.send(inputs.programs());
            });
        }
        Request::CheckLevelLimits(limits, reply) => {
            let _ =
                reply.send(session.as_ref().ok_or_else(no_show).and_then(|s| s.check_level_limits(limits)));
        }
        Request::SetSelectionMode(mode, reply) => {
            answer(out, session, reply, |s| {
                s.set_selection_mode(mode);
                Ok(())
            });
        }
        Request::RescanMedia(reply) => {
            answer(out, session, reply, |s| {
                s.rescan_media();
                Ok(())
            });
        }
        // (Taken before, in `run`: it concerns no show.)
        Request::WatchEffects(_) => {}
        // (Done by the gate.)
        Request::Redundancy(..) | Request::LinkNews | Request::FinishLink(_) => {}
        // (Taken before, in `run`.)
        #[cfg(test)]
        Request::End => {}
    }
}

/// Does what is asked of the working copy `id`.
fn working<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    id: WorkingId,
    request: WorkingRequest,
    notices: &mut Vec<Notice>,
) {
    let mut edit = |session: &mut Option<Session>, op: EditOp, run, reply: Reply| {
        let done = session.as_mut().ok_or_else(no_show).and_then(|s| s.edit_working(id, op, run, notices));
        // (Also where it is over by now.)
        let shown = publish_working(out, session);
        let _ = reply.send(done.map(|()| shown.map_or(0, |event| event.revision)));
    };
    match request {
        WorkingRequest::Edit(op, reply) => edit(session, *op, None, reply),
        WorkingRequest::EditInRun(op, run, reply) => edit(session, *op, Some(run), reply),
        WorkingRequest::LiveCue(cue) => {
            if let Some(s) = session.as_mut() {
                s.live_working(id, &cue);
            }
        }
        WorkingRequest::Preview(cue) => {
            if let Some(s) = session.as_mut() {
                s.preview_working(id, cue, None);
            }
        }
        WorkingRequest::PreviewAt(cue, at, until) => {
            if let Some(s) = session.as_mut() {
                s.preview_working(id, cue, Some((at, until)));
            }
        }
        WorkingRequest::Done(reply) => {
            let done = session.as_mut().ok_or_else(no_show).and_then(|s| s.finish_working(id));
            let answer = match done {
                Ok(Finished::Write(write, brought)) => {
                    return bring(out, session, write, brought, Answer::Working(reply), notices);
                }
                Ok(Finished::Draft(draft)) => Ok(WorkingDone::Draft(draft)),
                Ok(Finished::Unchanged) => Ok(WorkingDone::Written(revision())),
                Err(e) => Err(e),
            };
            publish_working(out, session);
            let _ = reply.send(answer);
        }
        WorkingRequest::Cancel => {
            if let Some(s) = session.as_mut() {
                s.cancel_working(id);
            }
            publish_working(out, session);
        }
    }
}

/// Puts a cue into the show with what it brings along ([`Session::bring`]).
fn bring<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    write: Write,
    brought: Brought,
    answer: Answer,
    notices: &mut Vec<Notice>,
) {
    let brings = match session.as_mut() {
        Some(s) => s.bring(write, brought, answer, notices),
        None => Some((answer, Err(no_show()))),
    };
    if brings.is_none() {
        // Its files are being copied, which the working copy shows.
        out.working_due.set(true);
    }
    finish_bringing(out, session, brings);
}

/// Shows what came of it and answers.
fn finish_bringing<S: EventSink>(out: &Out<S>, session: &mut Option<Session>, brings: Brings) {
    let Some((answer, done)) = brings else { return };
    let done = done.map(|()| publish(out, session));
    publish_working(out, session);
    answer.send(done);
}

/// Has `apply` set settings with this language. It is the program's before they are applied: what the backend still words
/// itself (native dialogs, titles of new cues) is in it then. Refused, the old one stays.
fn in_language<S: EventSink>(
    out: &Out<S>,
    language: &str,
    apply: impl FnOnce() -> Result<u64, Error>,
) -> Result<u64, Error> {
    let before = language::current();
    let after = language::apply(language);
    let result = apply();
    if result.is_err() {
        language::apply(&before.setting);
    } else if before.setting != after.setting || before.resolved != after.resolved {
        out.services.hub.language(&after);
        out.sink.language(&after);
    }
    result
}

/// This computer's settings while no show is open. After one they are read once from the settings file, where the show
/// has left them.
fn general_settings<S>(out: &Out<S>) -> LocalSettings {
    let mut general = out.general.borrow_mut();
    let read = || {
        let _waiting = jq_audio::this_thread_waits();
        // (What was still queued then is written soon; it was the show's last change.)
        out.services.writer.flush(GENERAL_FLUSH);
        LocalSettings::load_general(&out.services.settings_file).unwrap_or_default()
    };
    general.get_or_insert_with(read).clone()
}

/// Sets the settings of the open show; `stops`: also if cues have to be stopped for it.
fn set_settings<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    settings: LocalSettings,
    stops: bool,
    reply: &Reply,
    notices: &mut Vec<Notice>,
) {
    let language = settings.language.clone();
    let result = in_language(out, &language, || {
        session.as_mut().ok_or_else(no_show).and_then(|s| s.apply_settings(settings, stops, notices))?;
        Ok(publish(out, session))
    });
    let _ = reply.send(result);
}

/// Checks and keeps settings changed while no show is open; the next one opens with them.
fn set_general_settings<S>(out: &Out<S>, mut settings: LocalSettings) -> Result<(), Error> {
    settings.keep_own(&general_settings(out));
    settings.check(&jq_show::Show::default())?;
    let (path, saved) = (out.services.settings_file.clone(), settings.clone());
    out.services.writer.submit(Some(Key::new(path.clone(), "general settings")), move || {
        saved.save_general(&path).map_err(|e| Notice::SettingsNotSaved { error: e.into() })
    });
    out.general.replace(Some(settings));
    Ok(())
}

/// What is said to a request that needs a show while none is open.
fn no_show() -> Error {
    AppError::NoShow.into()
}

/// Has the open show do `change`, shows what came of it and answers with its revision.
fn answer<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    reply: Reply,
    change: impl FnOnce(&mut Session) -> Result<(), Error>,
) {
    answer_to(out, session, reply, true, change);
}

/// [`answer`]; `devices`: see [`publish_to`].
fn answer_to<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    reply: Reply,
    devices: bool,
    change: impl FnOnce(&mut Session) -> Result<(), Error>,
) {
    let done = session.as_mut().ok_or_else(no_show).and_then(change);
    let _ = reply.send(done.map(|()| publish_to(out, session, devices)));
}

/// Whether the remote devices see anything of an edit. They get no levels or effects of busses, and a dragged fader is
/// an edit with every move. (With another chain the problems of an effect cue may be others.)
fn concerns_devices(op: &EditOp) -> bool {
    !matches!(op, EditOp::SetBusLevel { .. } | EditOp::SetBusEffectOff { .. })
}

/// Shows what the saves done meanwhile changed and answers them.
fn finish_saves<S: EventSink>(out: &Out<S>, session: &mut Option<Session>, notices: &mut Vec<Notice>) {
    let Some(s) = session.as_mut() else { return };
    let done = s.collect_saves(notices);
    if done.is_empty() {
        return;
    }
    let revision = publish(out, session);
    for (reply, result) in done {
        let _ = reply.send(result.map(|()| revision));
    }
}

/// Opens `file` in place of the current show. The UI asked before, so the
/// old show's unsaved changes (and its autosave) are given up.
fn replace<S: EventSink>(
    out: &Out<S>,
    session: &mut Option<Session>,
    file: ShowFile,
    show_mode: bool,
    midi_tx: &Sender<Request>,
    notices: &mut Vec<Notice>,
) {
    finish_saves(out, session, notices);
    if let Some(mut old) = session.take() {
        end_show(out, &mut old);
        old.discard_autosave(None);
    }
    let opened = session.insert(open(out, file, show_mode, midi_tx, notices));
    opened.remember_path();
}

fn open<S: EventSink>(
    out: &Out<S>,
    file: ShowFile,
    show_mode: bool,
    midi_tx: &Sender<Request>,
    notices: &mut Vec<Notice>,
) -> Session {
    let _waiting = jq_audio::this_thread_waits();
    out.general.replace(None);
    let services = &out.services;
    Session::open(
        file,
        show_mode,
        services.settings_file.clone(),
        services.peaks.clone(),
        services.writer.clone(),
        midi_tx.clone(),
        services.libraries.clone(),
        services.inputs.clone(),
        notices,
    )
}

/// Opens and closes shows as the other computer does.
struct ShowHost<'a, S> {
    out: &'a Out<S>,
    midi_tx: &'a Sender<Request>,
}

impl<S: EventSink> redundancy::Host for ShowHost<'_, S> {
    fn open(&mut self, session: &mut Option<Session>, file: ShowFile, notices: &mut Vec<Notice>) {
        self.close(session, notices);
        *session = Some(open(self.out, file, true, self.midi_tx, notices));
    }

    /// Nobody was asked before: what is not saved is offered when the show is opened again.
    fn close(&mut self, session: &mut Option<Session>, notices: &mut Vec<Notice>) {
        finish_saves(self.out, session, notices);
        if let Some(mut old) = session.take() {
            end_show(self.out, &mut old);
            old.keep_autosave();
        }
    }
}

/// No meter of a show that goes stays up, and whoever waits for a cue to come into it is told.
fn end_show<S: EventSink>(out: &Out<S>, session: &mut Session) {
    session.drop_bringing();
    let meters = session.runner.end_meters();
    if !meters.is_empty() {
        out.sink.meters(meters);
    }
}

/// The runtime state (playhead, running cues) as it is `now`.
fn runtime_state<S>(out: &Out<S>, s: &Session, now: Instant) -> RuntimeState {
    let run = s.runner.state(now);
    let playhead_armed = run.playhead.is_none_or(|id| s.runner.is_armed(id));
    RuntimeState {
        run,
        playhead_armed,
        imports: s.imports(),
        searching: s.searching(),
        preview_busy: s.preview_busy(),
        preload: s.runner.preload(),
        inputs: s.input_states().clone(),
        redundancy: out.redundancy.borrow().clone(),
    }
}

/// Number of the last show view sent (0: none yet). Only the show thread
/// counts it up; it only ever grows, also across shows.
static REVISION: AtomicU64 = AtomicU64::new(0);

fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// The session's view, or without one the settings, numbered `revision`.
fn show_event<S>(out: &Out<S>, revision: u64, session: &Option<Session>) -> ShowEvent {
    match session {
        Some(s) => ShowEvent { revision, view: Some(Box::new(s.view())), settings: None },
        None => ShowEvent { revision, view: None, settings: Some(Box::new(general_settings(out))) },
    }
}

/// Sends the current show view as event and returns its revision, the reply
/// of the command that caused it: the view itself goes out only once, as the
/// event (the program's `Store::when_shown` waits for it). The
/// state goes first: after deleting the playhead cue the old state would
/// point the new view at a cue it no longer has until the next tick (GO
/// flashes disabled), while the new playhead is almost always in the old
/// view too.
fn publish<S: EventSink>(out: &Out<S>, session: &Option<Session>) -> u64 {
    publish_to(out, session, true)
}

/// [`publish`], to the remote devices only if the change concerns them (`devices`): the view they have stays right, only
/// its number is an older one.
fn publish_to<S: EventSink>(out: &Out<S>, session: &Option<Session>, devices: bool) -> u64 {
    if let Some(s) = session {
        emit_state(out, s, runtime_state(out, s, Instant::now()));
        // Opened, created, saved as another or renamed.
        if !s.is_copy() {
            out.services.recent.note(s.path(), &s.show().name);
        }
    }
    let next = revision() + 1;
    let event = show_event(out, next, session);
    REVISION.store(next, Ordering::Relaxed);
    if devices {
        out.services.hub.show(&event);
    }
    out.sink.show(event);
    out.working_due.set(true);
    next
}

/// Sends the working copy as it is now, if there is one, and that the one before is over if there is another or none.
/// Only to the program: the remote devices never see anything of it.
fn publish_working<S: EventSink>(out: &Out<S>, session: &mut Option<Session>) -> Option<WorkingEvent> {
    out.working_due.set(false);
    let view = session.as_mut().and_then(Session::working_view);
    let id = session.as_ref().and_then(Session::working_id);
    let send = |id, shown| {
        out.working_revision.update(|last| last + 1);
        let event = WorkingEvent { id, revision: out.working_revision.get(), shown };
        out.sink.working(event.clone());
        event
    };
    if let Some(before) = out.sent_working.replace(id).filter(|before| Some(*before) != id) {
        // (The show that knows of it is gone, or it was lost to a bug.)
        let end = session.as_ref().and_then(|s| s.working_end(before)).unwrap_or(WorkingEnd::ShowGone);
        send(before, Err(end));
    }
    Some(send(id?, Ok(Box::new(view?))))
}

/// The runtime state to the program and to the remote clients.
fn emit_state<S: EventSink>(out: &Out<S>, session: &Session, state: RuntimeState) {
    out.sink.state(&state);
    out.services.hub.state(&state, session.show());
    out.sent_state.replace(Some(state));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::EffectDisplay;
    use crate::remote::{self, Registry};
    use crate::testing::tempdir;

    mod storm;
    mod working;

    /// Passes on what the show thread tells the program.
    struct TestSink {
        shows: Sender<ShowEvent>,
        states: Sender<RuntimeState>,
        working: Sender<WorkingEvent>,
        meters: Sender<(Instant, Vec<LevelMeter>)>,
        /// Internal errors.
        failures: Arc<AtomicU64>,
    }

    impl EventSink for TestSink {
        fn show(&self, event: ShowEvent) {
            let _ = self.shows.send(event);
        }
        fn state(&self, state: &RuntimeState) {
            let _ = self.states.send(state.clone());
        }
        fn working(&self, event: WorkingEvent) {
            let _ = self.working.send(event);
        }
        fn meters(&self, meters: Vec<LevelMeter>) {
            let _ = self.meters.send((Instant::now(), meters));
        }
        fn notice(&self, notice: Notice) {
            if notice == Notice::InternalError {
                self.failures.fetch_add(1, Ordering::Relaxed);
            }
        }
        fn control(&self, _: ControlAction) {}
        fn osc_on_selected(&self, _: jq_core::osc::Message) {}
        fn language(&self, _: &LanguageInfo) {}
    }

    const PATIENCE: Duration = Duration::from_secs(10);

    /// A show thread as the program has it, with what it sends; its shows go into `dir`.
    struct Running {
        backend: Backend,
        shows: Receiver<ShowEvent>,
        states: Receiver<RuntimeState>,
        working: Receiver<WorkingEvent>,
        meters: Receiver<(Instant, Vec<LevelMeter>)>,
        displays: Receiver<Vec<EffectDisplay>>,
        hub: Hub,
        writer: Writer,
        recent: Arc<RecentShows>,
        dir: PathBuf,
        failures: Arc<AtomicU64>,
    }

    impl Running {
        /// Creates a show; the answer comes once it is open.
        fn create(&self, name: &str) -> Receiver<Result<u64, Error>> {
            let (reply, answer) = mpsc::channel();
            let options =
                Box::new(NewShowOptions { dir: Some(self.dir.clone()), ..NewShowOptions::default() });
            self.backend.send(Request::New { name: name.into(), options, reply }).unwrap();
            answer
        }

        /// A show with one sound cue of half a second, open. Of `sample` 1 is −90 dB: nobody hears the test on this
        /// machine's device.
        fn with_sound(&self, sample: impl Fn(usize) -> i16) -> Cue {
            self.with_waits(0);
            let frames = remote::render::RATE as usize / 2;
            let mut wav = remote::render::wav_header(frames).to_vec();
            (0..frames).for_each(|i| wav.extend([sample(i).to_le_bytes(); 2].as_flattened()));
            let file = self.dir.join("quiet.wav");
            std::fs::write(&file, wav).unwrap();
            let import = crate::session::Import { copy_outside: false, ..Default::default() };
            let add = EditOp::AddSounds { paths: vec![file], index: None, import, group: None };
            self.backend.ask_blocking(|reply| Request::Edit(Box::new(add), reply), PATIENCE).unwrap();
            self.shows.try_iter().last().unwrap().view.unwrap().show.cues[0].clone()
        }

        /// A show with `count` wait cues, open; their ids.
        fn with_waits(&self, count: usize) -> Vec<CueId> {
            self.create("One").recv_timeout(PATIENCE).unwrap().unwrap();
            for _ in 0..count {
                let wait = Box::new(EditOp::AddWait { index: None, group: None });
                self.backend.ask_blocking(|reply| Request::Edit(wait, reply), PATIENCE).unwrap();
            }
            let view = self.shows.try_iter().last().unwrap().view.unwrap();
            view.show.cues.iter().map(|cue| cue.id).collect()
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.backend.send(Request::End);
        }
    }

    fn running(dir: &std::path::Path) -> Running {
        let (writer, writes) = Writer::spawn();
        let recent = Arc::new(RecentShows::default());
        let (displays_tx, displays) = mpsc::channel();
        let services = Services {
            settings_file: dir.join("settings.json"),
            peaks: Arc::new(PeakCache::disabled()),
            writer: writer.clone(),
            libraries: Arc::new(library::Libraries::bundled()),
            recent: recent.clone(),
            hub: Hub::default(),
            inputs: Arc::new(crate::session::FakeInputs::default()),
            displays: Arc::new(move |shown| drop(displays_tx.send(shown))),
            redundancy: redundancy::tests::alone(dir),
        };
        let hub = services.hub.clone();
        let ((shows_tx, shows), (states_tx, states)) = (mpsc::channel(), mpsc::channel());
        let (meters_tx, meters) = mpsc::channel();
        let (working_tx, working) = mpsc::channel();
        let failures = Arc::new(AtomicU64::new(0));
        let sink = TestSink {
            shows: shows_tx,
            states: states_tx,
            working: working_tx,
            meters: meters_tx,
            failures: failures.clone(),
        };
        let previews = Arc::new(remote::Previews::new(dir.join("previews")));
        let tx = spawn(sink, services, writes, move |backend| {
            let assets = Arc::new(|_: &str| None);
            let shared = remote::Shared::new(backend, Hub::default(), Registry::detached(), assets, previews);
            Remote::new(shared, Arc::new(|_| {}))
        });
        let (backend, dir) = (Backend::new(tx), dir.to_owned());
        Running { backend, shows, states, working, meters, displays, hub, writer, recent, dir, failures }
    }

    /// The playhead moved by the operator is in the next state at once, not at the next state interval, so a held
    /// arrow key (faster than the interval) steps on from where the last step took it.
    #[test]
    fn a_state_follows_an_operators_request_at_once() {
        let dir = tempdir("state");
        let running = running(&dir);
        let cues = running.with_waits(3);
        let moved_to = |cue: CueId| {
            running.backend.send(Request::Action(Action::SetPlayhead(cue))).unwrap();
            let sent = Instant::now();
            while running.states.recv_timeout(PATIENCE).unwrap().run.playhead != Some(cue) {}
            sent.elapsed()
        };
        moved_to(cues[0]);
        // Right after a state, the interval would hold the next one back; a busy machine may delay one.
        let fastest = (0..6).map(|i| moved_to(cues[1 + i % 2])).min().unwrap();
        assert!(fastest < STATE_INTERVAL / 2, "{fastest:?}");
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The state last sent is the show's, also where one went out with a view and all was as before by the next tick:
    /// the program would go on with what is over.
    #[test]
    fn the_last_state_sent_is_the_present_one() {
        let dir = tempdir("last-state");
        let running = running(&dir);
        let cues = running.with_waits(2);
        for round in 0..30 {
            let edit = || {
                let wait = Box::new(EditOp::AddWait { index: None, group: None });
                running.backend.send(Request::Edit(wait, mpsc::channel().0)).unwrap();
            };
            // While the first is done the others queue up, so one tick follows them all.
            edit();
            running.backend.send(Request::Action(Action::SetPlayhead(cues[1]))).unwrap();
            edit();
            running.backend.send(Request::Action(Action::SetPlayhead(cues[0]))).unwrap();
            std::thread::sleep(STATE_INTERVAL * 2);
            let last = running.states.try_iter().last();
            assert!(last.is_none_or(|state| state.run.playhead == Some(cues[0])), "round {round}");
        }
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Saving, the question before closing and opening another show, with a disk that does not respond: a GO works
    /// meanwhile, and nothing of the save is lost.
    #[test]
    fn a_save_never_holds_up_a_go() {
        let dir = tempdir("save");
        let running = running(&dir);
        let cue = running.with_waits(1)[0];
        let Running { backend, shows, states, writer, recent, .. } = &running;
        let new = |name: &str| running.create(name);

        let release = writer.hold();
        let ((save, saved), (check, checked)) = (mpsc::channel(), mpsc::channel());
        backend.send(Request::Save(save)).unwrap();
        backend.send(Request::CloseCheck(check)).unwrap();
        backend.send(Request::Action(Action::SetPlayhead(cue))).unwrap();
        backend.send(Request::Action(Action::Go)).unwrap();
        while !states.recv_timeout(PATIENCE).unwrap().run.fading.iter().any(|f| f.cue == cue) {}
        assert!(saved.try_recv().is_err(), "not told before it is on disk");
        // Closing learns at last that the show is not saved.
        assert!(checked.recv_timeout(PATIENCE).unwrap().unwrap().dirty);
        // Another show waits for the save.
        let second = new("Two");
        drop(release);
        saved.recv_timeout(PATIENCE).unwrap().unwrap();
        let file = ShowFile::load(&dir.join("One/One.jqshow")).unwrap();
        assert_eq!(file.show.cues.len(), 1);
        second.recv_timeout(PATIENCE).unwrap().unwrap();
        let views = shows.try_iter().filter_map(|event| event.view).collect::<Vec<_>>();
        assert_eq!(views.last().unwrap().name, "Two");
        assert!(views.iter().any(|view| view.name == "One" && !view.dirty), "shown as saved");
        // With the disk well again closing asks nothing.
        let (check, checked) = mpsc::channel();
        backend.send(Request::CloseCheck(check)).unwrap();
        assert!(!checked.recv_timeout(PATIENCE).unwrap().unwrap().dirty);
        // Closing leaves no show, also for the next start; the list still has both.
        backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
        assert!(shows.try_iter().last().unwrap().view.is_none());
        let (check, checked) = mpsc::channel();
        backend.send(Request::CloseCheck(check)).unwrap();
        assert!(checked.recv_timeout(PATIENCE).unwrap().is_none());
        let names: Vec<_> = recent.list().into_iter().map(|show| show.name).collect();
        assert_eq!(names, ["Two", "One"]);
        writer.flush_all();
        assert_eq!(jq_core::Startup::read(&dir.join("settings.json"), false), jq_core::Startup::Nothing);
        let writer = writer.clone();
        drop(running);
        writer.flush_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Without a show the settings are set all the same, and the next show opens with them. Set in the moment one opens,
    /// they leave alone what is the show's.
    #[test]
    fn settings_are_set_without_a_show() {
        let dir = tempdir("general-settings");
        let running = running(&dir);
        let without = || {
            let event = running.backend.ask_blocking(Request::View, PATIENCE).unwrap();
            assert!(event.view.is_none());
            *event.settings.unwrap()
        };
        let set = |settings: LocalSettings| {
            running
                .backend
                .ask_blocking(|reply| Request::SetGeneralSettings(Box::new(settings), reply), PATIENCE)
        };
        let view = || running.shows.try_iter().last().unwrap().view.unwrap();

        set(LocalSettings { fade_all: 2.0, osc_listen: Some(53000), ..without() }).unwrap();
        assert_eq!(running.shows.try_iter().last().unwrap().settings.unwrap().fade_all, 2.0);
        assert!(set(LocalSettings { fade_all: -1.0, ..without() }).is_err());
        assert_eq!(without().fade_all, 2.0, "nothing of what was refused");
        // What the program sets by itself is not set with them.
        set(LocalSettings { osc_listen: None, last_show: Some("/elsewhere".into()), ..without() }).unwrap();
        assert_eq!(without().last_show, None);

        running.with_waits(0);
        running.create("Two").recv_timeout(PATIENCE).unwrap().unwrap();
        let mut settings = view().settings;
        assert_eq!((settings.fade_all, settings.osc_listen), (2.0, None));
        settings.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
        settings.fade_all = 4.0;
        let request = |reply| Request::SetSettings(Box::new(settings), reply);
        running.backend.ask_blocking(request, PATIENCE).unwrap();
        // By now there is a show.
        set(LocalSettings { end_warning: 7.0, fade_all: 4.0, ..LocalSettings::default() }).unwrap();
        let settings = view().settings;
        assert_eq!((settings.end_warning, settings.osc_hosts.len()), (7.0, 1));

        // Closed again: as the show has left them, without what is its own.
        running.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
        let settings = without();
        assert_eq!((settings.fade_all, settings.end_warning), (4.0, 7.0));
        assert!(settings.osc_hosts.is_empty() && settings.new_show.dir.is_some());
        set(LocalSettings { fade_all: 3.0, ..settings }).unwrap();
        running.writer.flush_all();
        let path = dir.join("settings.json");
        let general = LocalSettings::load_general(&path).unwrap();
        assert_eq!(general.fade_all, 3.0);
        assert!(std::fs::read_to_string(path).unwrap().contains("10.0.0.5:8000"), "the show keeps its own");
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bus moved live is in the program's state, and neither that nor an edit of its level sends the devices anything.
    #[test]
    fn a_moving_bus_is_none_of_the_devices_business() {
        let dir = tempdir("bus-level");
        let running = running(&dir);
        running.with_waits(1);
        let mut feeds = running.hub.subscribe();
        // As a device that has just joined asks.
        running.backend.ask_blocking(Request::View, PATIENCE).unwrap();
        assert!(feeds.state.has_changed().unwrap());
        feeds.state.mark_unchanged();
        let main = || jq_show::Bus::MAIN.to_owned();
        for db in 1..20 {
            let db = -f64::from(db);
            let level = jq_core::Control::BusLevel { bus: main(), db, fade: 0.0, relative: false };
            running.backend.send(Request::Control(level)).unwrap();
            while running.states.recv_timeout(PATIENCE).unwrap().run.busses[0].level_db != db {}
        }
        for (run, level_db) in [(1, -1.0), (1, -3.0), (2, -2.0)] {
            let op = Box::new(EditOp::SetBusLevel { bus: main(), level_db });
            running.backend.ask_blocking(|reply| Request::EditInRun(op, run, reply), PATIENCE).unwrap();
        }
        assert_eq!(running.shows.try_iter().last().unwrap().view.unwrap().show.busses[0].level_db, -2.0);
        assert!(!feeds.state.has_changed().unwrap() && !feeds.show.has_changed().unwrap());
        let wait = Box::new(EditOp::AddWait { index: None, group: None });
        running.backend.ask_blocking(|reply| Request::Edit(wait, reply), PATIENCE).unwrap();
        assert!(feeds.show.has_changed().unwrap());
        assert!(running.meters.try_recv().is_err(), "nothing plays");
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Meters come at the engine's pace at most, end at 0, and stay at rest; a show that is closed takes its down.
    #[test]
    fn meters_are_sent_in_their_time_and_come_to_rest() {
        let dir = tempdir("meters");
        let running = running(&dir);
        let cue = running.with_sound(|_| 1).id;
        let play = || running.backend.send(Request::Action(Action::StartCue(cue))).unwrap();
        let next = || {
            let (at, meters) = running.meters.recv_timeout(PATIENCE).unwrap();
            assert_eq!(meters[0].of, jq_core::MeterOf::Bus(jq_show::Bus::MAIN.into()), "{meters:?}");
            (at, meters[0].left)
        };

        play();
        let mut sent = vec![next()];
        while sent.last().unwrap().1 > 0.0 {
            sent.push(next());
        }
        assert!(sent.len() > 4, "{sent:?}");
        let took = sent.last().unwrap().0 - sent[0].0;
        assert!(took >= Duration::from_millis(33) * (sent.len() as u32 - 2), "{sent:?}");
        assert!(running.meters.recv_timeout(Duration::from_millis(300)).is_err(), "at rest");

        play();
        assert!(next().1 > 0.0);
        running.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
        let last = running.meters.try_iter().last().unwrap().1;
        assert_eq!((last[0].left, last[0].right), (0.0, 0.0));
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What goes through an effect is shown while somebody looks at it and it is heard; with the show closed it falls.
    #[test]
    fn what_goes_through_a_watched_effect_is_shown() {
        let dir = tempdir("displays");
        let running = running(&dir);
        let mut cue = running.with_sound(|i| if i / 24 % 2 == 0 { 1 } else { -1 });
        let eq = jq_show::Effect::new(jq_show::EffectKind::new(jq_show::EffectType::Eq, false));
        let of = MeterOf::CueEffect(cue.id, eq.id);
        *cue.kind.effects_mut().unwrap() = vec![eq].into();
        let id = cue.id;
        let update = Box::new(EditOp::UpdateCue { cue: Box::new(cue) });
        running.backend.ask_blocking(|reply| Request::Edit(update, reply), PATIENCE).unwrap();
        let play = || running.backend.send(Request::Action(Action::StartCue(id))).unwrap();
        play();
        assert!(running.displays.recv_timeout(Duration::from_millis(300)).is_err(), "nobody looks");

        running.backend.send(Request::WatchEffects(vec![of.clone()])).unwrap();
        play();
        let shown = running.displays.recv_timeout(PATIENCE).unwrap();
        assert!(shown.len() == 1 && shown[0].of == of && shown[0].shown.is_some(), "{shown:?}");
        running.backend.ask_blocking(Request::CloseShow, PATIENCE).unwrap();
        while running.displays.recv_timeout(PATIENCE).unwrap()[0].shown.is_some() {}
        assert!(running.displays.recv_timeout(Duration::from_millis(300)).is_err(), "and that is all");
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The devices are listed off the show thread, also with no show open.
    #[test]
    fn inputs_are_listed_on_a_thread_of_their_own() {
        let dir = tempdir("list-inputs");
        let running = running(&dir);
        let host = Some("ALSA".to_owned());
        let listed =
            running.backend.ask_blocking(|reply| Request::ListInputs(host, reply), PATIENCE).unwrap();
        assert_eq!((listed.host.as_str(), &listed.hosts[..]), ("ALSA", &["jq-list-inputs".to_owned()][..]));
        let programs = running.backend.ask_blocking(Request::ListPrograms, PATIENCE).unwrap().unwrap();
        assert_eq!(programs[0].name, "jq-list-programs");
        drop(running);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn internal_errors_are_reported_at_most_every_interval() {
        let mut every = Every::new(INTERNAL_ERROR_INTERVAL);
        let start = Instant::now();
        assert!(every.due(start), "the first one at once");
        assert!(!every.due(start + POLL), "not again on the next tick");
        assert!(!every.due(start + INTERNAL_ERROR_INTERVAL / 2));
        assert!(every.due(start + INTERNAL_ERROR_INTERVAL));
    }
}
