//! Show thread: owns the session, takes requests from the UI and pushes
//! state to it through an [`EventSink`]. The UI never holds show state of its
//! own; if it hangs, playback and fades go on.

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
    Action, LocalSettings, NewShowOptions, Notice, PeakCache, SaveAsOptions, SelectionMode, Startup, State,
};
use jq_show::{Cue, CueId, LevelChanges, LevelLimits, ShowFile, StopwatchAction};

use crate::channel::Backend;
use crate::error::{AppError, Error};
use crate::language::{self, LanguageInfo};
use crate::library;
use crate::new_show;
use crate::recent::RecentShows;
use crate::remote::{Hub, Remote};
use crate::save_as::Prepared;
use crate::session::{EditOp, ImportState, LearnTarget, Session, ShowView, UsedMedia};
use crate::writer::{Key, Writer};

/// The web remote's events (`remote::Hub`): what the page shows of the data the program gets through its [`EventSink`]
/// as it is (`remote::view`).
pub const EVENT_STATE: &str = "state";
pub const EVENT_SHOW: &str = "show";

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
/// Machine settings, in the app's config folder.
pub const SETTINGS_FILE: &str = "settings.json";

/// What the show thread tells the frontend. Called on the show thread: an
/// implementation hands the event on and must never block. The web remote is
/// fed apart from it (`Services::hub`).
pub trait EventSink: Send + 'static {
    /// The show view with its revision.
    fn show(&self, event: ShowEvent);
    /// The runtime state: playhead, running cues, imports.
    fn state(&self, state: &RuntimeState);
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
}

/// The machine's settings file in the app's config folder (`.` without one).
pub fn settings_file(config_dir: Option<&Path>) -> PathBuf {
    config_dir.unwrap_or(Path::new(".")).join(SETTINGS_FILE)
}

/// The show thread's way out: the frontend and the shared services.
struct Out<S> {
    sink: S,
    services: Services,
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
    Save(Reply),
    /// A save has come to its end: wakes the show thread to take it (see
    /// [`Session::collect_saves`]).
    SaveDone,
    View(Reply<ShowEvent>),
    /// How a cue sounds in a remote device's preview (`remote/render.rs`),
    /// and whether cues run.
    RemotePreview(CueId, Reply<(jq_core::PreviewSound, bool)>),
    Action(Action),
    /// A control with values (a load at a time), as OSC sends them (no reply).
    Control(jq_core::Control),
    /// Starts, stops or resets a stopwatch of the show (no reply).
    Stopwatch(String, StopwatchAction),
    Edit(Box<EditOp>, Reply),
    /// An edit in a run of them under this id (a number field stepped several
    /// times in a row), which one undo takes back (see [`Session::edit_in_run`]).
    EditInRun(Box<EditOp>, u64, Reply),
    /// A cue still being edited; running cues follow it (no reply).
    LiveCue(Box<Cue>),
    /// Preview of a cue's file from a position to an end (seconds, default: the file's end; no reply).
    PreviewAt(CueId, f64, Option<f64>),
    SetKeepAwake(bool, Reply),
    SetShowMode(bool, Reply),
    Rename(String, Reply),
    /// The media folder and the stored paths to copy for "save as"
    /// (see [`Session::save_as_plan`]).
    SaveAsPlan(Sender<Result<(PathBuf, Vec<String>), Error>>),
    /// Goes on as a new show (see [`Session::save_as`]), prepared as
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
    /// The messages of a packet from an OSC listener.
    Osc(Vec<jq_core::osc::Message>),
    /// An OSC message about the selected cues, as [`EventSink::osc_on_selected`] gave it, with them.
    OscOnSelected(jq_core::osc::Message, Vec<CueId>),
    /// What was typed into the command line, with the selected cues. Answered with what came of it.
    Command(Box<Command>, Vec<CueId>, Reply<Result<Done, command::Problem>>),
    /// The show opened at startup has run for a while, so it did not crash
    /// the app.
    StartupSurvived,
    MidiLearn(Option<LearnTarget>, Reply),
    SetSettings(Box<LocalSettings>, Reply),
    SetAudioDir(Option<PathBuf>, Reply),
    SetMediaDir(PathBuf, Reply),
    SetLayout(Option<serde_json::Value>, Reply),
    SetSelectionMode(SelectionMode, Reply),
    RescanMedia(Reply),
    /// Which cues new level limits would change; changes nothing.
    CheckLevelLimits(LevelLimits, Reply<LevelChanges>),
    /// What closing the window would interrupt; `None` without a show.
    CloseCheck(Sender<Option<CloseCheck>>),
    /// The media folder and the stored paths the show may still need
    /// (see [`Session::used_media`]), for tidying up the media folder.
    UsedMedia(Sender<Result<UsedMedia, Error>>),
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
    /// A remote device's preview is refused now, as cues run ([`Session::preview_busy`]).
    pub preview_busy: bool,
    /// How much of the cues that can be started directly is in memory.
    pub preload: jq_core::PreloadState,
}

/// The show view with its number, so a window can tell which of two views is
/// newer and a caller can wait for the view its command caused.
#[derive(Clone, Debug)]
pub struct ShowEvent {
    pub revision: u64,
    /// `None` while no show is open.
    pub view: Option<Box<ShowView>>,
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
            run(Out { sink, services }, rx, midi_tx, writes, remote)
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
    let mut last_state = Instant::now();
    // The state last sent; an unchanged one (a quiet show) is not sent
    // again, so the UI does not render 20 times a second for nothing. A
    // reloaded UI gets the state with `Request::View`.
    let mut sent_state: Option<RuntimeState> = None;
    // A tick looked at the show but its state was not due yet. The next
    // state must not wait for an idle poll: the last change before the show
    // falls quiet (a fade reaching silence, the cue leaving the list) would
    // stand for up to `IDLE_POLL`.
    let mut state_pending = false;
    let (mut media, mut autosave) = (Every::new(MEDIA_INTERVAL), Every::new(AUTOSAVE_INTERVAL));
    let mut internal_errors = Every::new(INTERNAL_ERROR_INTERVAL);
    // Requests waiting for a save to end, and since when.
    let mut waiting: VecDeque<(Request, Instant)> = VecDeque::new();
    loop {
        let wait = match session.as_ref() {
            Some(s) if !s.runner.is_quiet() => POLL,
            Some(s) if s.runner.is_lively() => LIVELY_POLL,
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
        let mut handle = |session: &mut Option<Session>, r| {
            let handled = catch_unwind(AssertUnwindSafe(|| handle(&out, session, r, &midi_tx, &mut notices)));
            failed |= handled.is_err();
        };
        let now = Instant::now();
        for r in requests {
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
            }
            state_pending = false;
            if let Some(s) = session.as_mut() {
                let now = Instant::now();
                s.runner.tick(now);
                if autosave.due(now) {
                    s.autosave_tick(now);
                }
                s.update_busy();
                if media.due(now) {
                    view_changed |= s.media_tick(&mut notices);
                    view_changed |= s.audio_tick(&mut notices);
                    view_changed |= s.midi_out_tick(&mut notices);
                }
                notices.extend(s.runner.take_notices());
                state_pending = !operated && now.duration_since(last_state) < STATE_INTERVAL;
                if !state_pending {
                    last_state = now;
                    let state = runtime_state(s, now);
                    if sent_state.as_ref() != Some(&state) {
                        emit_state(&out, s, &state);
                        sent_state = Some(state);
                    }
                }
            }
            if view_changed {
                publish(&out, &session);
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
            | Request::Control(_)
            | Request::Stopwatch(..)
            | Request::Edit(..)
            | Request::EditInRun(..)
            | Request::LiveCue(_)
            | Request::PreviewAt(..)
            | Request::Midi(_)
            | Request::Osc(_)
            | Request::OscOnSelected(..)
            | Request::Command(..)
            | Request::SetShowMode(..)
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
        Request::Save(_) | Request::SaveAs { .. } => s.is_saving_as(),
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
    notices: &mut Vec<Notice>,
) {
    let no_show = || Err::<u64, Error>(AppError::NoShow.into());
    match request {
        Request::Open(path, reply) => {
            // A show opens ready to run; a new one ready to fill.
            let result = ShowFile::load(&path).map_err(Error::from).map(|file| {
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
                closed.discard_autosave(None);
                closed.forget_path();
            }
            let _ = reply.send(Ok(publish(out, session)));
        }
        Request::Save(reply) => match session.as_mut() {
            Some(s) => s.save(reply),
            None => drop(reply.send(no_show())),
        },
        Request::SaveDone => finish_saves(out, session, notices),
        Request::View(reply) => {
            // The UI asks on start (also after a reload), the state comes with it.
            if let Some(s) = session {
                emit_state(out, s, &runtime_state(s, Instant::now()));
            }
            // Numbered like the last `show` event: a window takes whichever of the two is newer.
            let _ = reply.send(Ok(show_event(revision(), session)));
        }
        Request::Action(action) => {
            if let Some(s) = session.as_mut() {
                s.act(action, Instant::now());
            }
        }
        Request::Control(control) => {
            if let Some(s) = session.as_mut() {
                s.control(control, Instant::now());
            }
        }
        Request::Stopwatch(id, action) => {
            if let Some(s) = session.as_mut() {
                s.runner.stopwatch(&id, action, Instant::now());
            }
        }
        Request::Edit(op, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.edit(*op, notices).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::EditInRun(op, run, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.edit_in_run(*op, run, notices).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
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
        Request::SetKeepAwake(enabled, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.set_keep_awake(enabled, notices).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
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
        Request::Osc(messages) => {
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
                None => Err(AppError::NoShow.into()),
            };
            let _ = reply.send(result);
        }
        Request::MidiLearn(action, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.midi_learn(action).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::Recover(apply, reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    s.recover(apply, notices);
                    Ok(publish(out, session))
                }
                None => no_show(),
            };
            let _ = reply.send(result);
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
            let result = match session.as_mut() {
                Some(s) => s.rename(&name).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::RemotePreview(id, reply) => {
            let _ = reply.send(
                session
                    .as_ref()
                    .ok_or_else(|| Error::from(AppError::NoShow))
                    .and_then(|s| s.remote_preview(id)),
            );
        }
        Request::SaveAsPlan(reply) => {
            let _ = reply.send(
                session.as_ref().ok_or_else(|| Error::from(AppError::NoShow)).and_then(Session::save_as_plan),
            );
        }
        Request::SaveAs { prepared, options, reply } => match session.as_mut() {
            Some(s) => s.save_as(prepared, options, reply),
            None => {
                prepared.undo();
                let _ = reply.send(no_show());
            }
        },
        Request::SetShowMode(enabled, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.set_show_mode(enabled, notices).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::CloseCheck(reply) => {
            let _ = reply.send(session.as_ref().map(|s| s.close_check(Instant::now())));
        }
        Request::UsedMedia(reply) => {
            let _ = reply.send(
                session.as_ref().ok_or_else(|| Error::from(AppError::NoShow)).and_then(Session::used_media),
            );
        }
        Request::SetSettings(settings, reply) => {
            // Before the settings are applied: what the backend still words itself (native dialogs, titles of new
            // cues) is in the new language.
            let before = language::current();
            let after = language::apply(&settings.language);
            let changed = before.setting != after.setting || before.resolved != after.resolved;
            let result = match session.as_mut() {
                Some(s) => s.set_settings(*settings, notices),
                None => no_show().map(|_| ()),
            }
            .map(|()| publish(out, session));
            if result.is_err() {
                // Not applied: the old language stays.
                language::apply(&before.setting);
            } else if changed {
                out.services.hub.language(&after);
                out.sink.language(&after);
            }
            let _ = reply.send(result);
        }
        Request::SetAudioDir(dir, reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    s.set_audio_dir(dir);
                    Ok(publish(out, session))
                }
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::SetMediaDir(dir, reply) => {
            let result = match session.as_mut() {
                Some(s) => s.set_media_dir(dir).map(|()| publish(out, session)),
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::SetLayout(layout, reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    s.set_layout(layout);
                    Ok(publish(out, session))
                }
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::CheckLevelLimits(limits, reply) => {
            let result = match session.as_ref() {
                Some(s) => s.check_level_limits(limits),
                None => Err(AppError::NoShow.into()),
            };
            let _ = reply.send(result);
        }
        Request::SetSelectionMode(mode, reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    s.set_selection_mode(mode);
                    Ok(publish(out, session))
                }
                None => no_show(),
            };
            let _ = reply.send(result);
        }
        Request::RescanMedia(reply) => {
            let result = match session.as_mut() {
                Some(s) => {
                    s.rescan_media();
                    Ok(publish(out, session))
                }
                None => no_show(),
            };
            let _ = reply.send(result);
        }
    }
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
    if let Some(old) = session.take() {
        old.discard_autosave(None);
    }
    let services = &out.services;
    let mut opened = Session::open(
        file,
        show_mode,
        services.settings_file.clone(),
        services.peaks.clone(),
        services.writer.clone(),
        midi_tx.clone(),
        services.libraries.clone(),
        notices,
    );
    opened.remember_path();
    *session = Some(opened);
}

/// The runtime state (playhead, running cues) as it is `now`.
fn runtime_state(s: &Session, now: Instant) -> RuntimeState {
    let run = s.runner.state(now);
    let playhead_armed = run.playhead.is_none_or(|id| s.runner.is_armed(id));
    RuntimeState {
        run,
        playhead_armed,
        imports: s.imports(),
        searching: s.searching(),
        preview_busy: s.preview_busy(),
        preload: s.runner.preload(),
    }
}

/// Number of the last show view sent (0: none yet). Only the show thread
/// counts it up; it only ever grows, also across shows.
static REVISION: AtomicU64 = AtomicU64::new(0);

fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// The session's view, numbered `revision`.
fn show_event(revision: u64, session: &Option<Session>) -> ShowEvent {
    ShowEvent { revision, view: session.as_ref().map(|s| Box::new(s.view())) }
}

/// Sends the current show view as event and returns its revision, the reply
/// of the command that caused it: the view itself goes out only once, as the
/// event (the program's `Store::when_shown` waits for it). The
/// state goes first: after deleting the playhead cue the old state would
/// point the new view at a cue it no longer has until the next tick (GO
/// flashes disabled), while the new playhead is almost always in the old
/// view too.
fn publish<S: EventSink>(out: &Out<S>, session: &Option<Session>) -> u64 {
    if let Some(s) = session {
        emit_state(out, s, &runtime_state(s, Instant::now()));
        // Opened, created, saved as another or renamed.
        out.services.recent.note(s.path(), &s.show().name);
    }
    let next = revision() + 1;
    let event = show_event(next, session);
    REVISION.store(next, Ordering::Relaxed);
    out.services.hub.show(&event);
    out.sink.show(event);
    next
}

/// The runtime state to the program and to the remote clients.
fn emit_state<S: EventSink>(out: &Out<S>, session: &Session, state: &RuntimeState) {
    out.sink.state(state);
    out.services.hub.state(state, session.show());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{self, Registry};

    /// Passes on what the show thread tells the program.
    struct TestSink {
        shows: Sender<ShowEvent>,
        states: Sender<RuntimeState>,
    }

    impl EventSink for TestSink {
        fn show(&self, event: ShowEvent) {
            let _ = self.shows.send(event);
        }
        fn state(&self, state: &RuntimeState) {
            let _ = self.states.send(state.clone());
        }
        fn notice(&self, _: Notice) {}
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
        writer: Writer,
        recent: Arc<RecentShows>,
        dir: PathBuf,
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

    fn running(dir: &std::path::Path) -> Running {
        let (writer, writes) = Writer::spawn();
        let recent = Arc::new(RecentShows::default());
        let services = Services {
            settings_file: dir.join("settings.json"),
            peaks: Arc::new(PeakCache::disabled()),
            writer: writer.clone(),
            libraries: Arc::new(library::Libraries::bundled()),
            recent: recent.clone(),
            hub: Hub::default(),
        };
        let ((shows_tx, shows), (states_tx, states)) = (mpsc::channel(), mpsc::channel());
        let sink = TestSink { shows: shows_tx, states: states_tx };
        let previews = Arc::new(remote::render::Previews::new(dir.join("previews")));
        let tx = spawn(sink, services, writes, move |backend| {
            let shared = remote::server::Shared {
                backend,
                hub: Hub::default(),
                registry: Registry::detached(),
                assets: Arc::new(|_: &str| None),
                instance: String::new(),
                language: Arc::new(language::current),
                previews,
                limits: remote::connections::Limits::default(),
            };
            Remote::new(shared, Arc::new(|_| {}))
        });
        Running { backend: Backend::new(tx), shows, states, writer, recent, dir: dir.to_owned() }
    }

    /// A folder of its own for a test, empty.
    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-backend-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The playhead moved by the operator is in the next state at once, not at the next state interval, so a held
    /// arrow key (faster than the interval) steps on from where the last step took it.
    #[test]
    fn a_state_follows_an_operators_request_at_once() {
        let dir = test_dir("state");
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

    /// Saving, the question before closing and opening another show, with a disk that does not respond: a GO works
    /// meanwhile, and nothing of the save is lost.
    #[test]
    fn a_save_never_holds_up_a_go() {
        let dir = test_dir("save");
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
