//! Two computers with the same show: the primary is operated, the backup does the same beside it and can take over.
//!
//! `Redundancy` belongs to the show thread, beside the session, and outlives the shows. It has the connection
//! ([`jq_link`]) and keeps the two together: `Redundancy::poll` does what the other one has told, before the runner's
//! tick, and `Redundancy::tell` tells what was done here, after it. Nothing here waits for the network, the disk or the
//! packing of a show. Who leads is decided in `course`, which version of a show is the newer one in `versions`, and
//! what a computer that does not lead still does in `gate`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jq_core::error::{AppError, Error};
use jq_core::{HeldMessage, Notice, PeakCache, RedundancyRole, RedundancySettings, SharedSettings};
use jq_i18n::Detail;
use jq_link::{Config, Event, Hello, Link, Opener, Peer, Search, tidy_name};
pub use jq_link::{Found, Lost, PairingError, Refusal, Tcp};
use jq_show::{CueId, MediaPlace, SHOW_FILE_EXTENSION, Show, ShowFile, files, paths};

use crate::backend::{Reply, Request};
use crate::random::random_hex;
use crate::recent::RecentShows;
use crate::session::Session;
use crate::session::redundancy::{copy_folder, copy_path};
use crate::writer::{self, Writer};

mod addresses;
mod alarm;
mod course;
pub(crate) mod gate;
mod known;
mod lead;
mod limits;
mod media;
mod message;
mod old;
mod packer;
mod pulse;
mod reports;
mod state;
#[cfg(test)]
pub(crate) mod tests;
mod tone;
mod versions;

use addresses::Addresses;
pub use alarm::{Failure, Sound, Tone};
use course::{Course, Step};
use known::KnownFile;
use lead::{Follower, Tracked};
use limits::Able;
use media::MediaPart;
pub(crate) use media::place_but;
pub use media::{ContentHash, Media, MediaFile, MediaProblem, NoFolder, Trial};
use media::{is_kept_version, own_path, place_with};
pub use message::Message;
use message::{Offer, SentShow, Standing};
use old::{OldVersion, OldVersions};
use packer::{Mark, Packer};
pub use pulse::Beat;
use pulse::{Pulse, Watching};
use reports::Following;
pub use state::{
    Answer, Crossed, FolderQuestion, Health, Hears, LastCommand, LastGo, Limit, Limits, LinkState, Listens,
    MediaCopy, NotReady, PeerState, Phase, Pilot, Question, RedundancyState, Sends, Silence, Taken, TakenBy,
    Together, Trouble, Unsent, VersionInfo,
};
use tone::Tones;
pub use tone::tones_of;
use versions::{Relation, Version, changes_since, relation};

/// The settings that both have, in the folder of a copy.
const SETTINGS: &str = "settings.json";
/// How soon the primary tries again to listen on a port that could not be opened.
const RETRY: Duration = Duration::from_secs(3);
/// After it has made way for the other one ([`Redundancy::make_way`]) a computer listens for so long, then tries for as long to
/// reach the other one as before, and so on until they meet.
const TURN: Duration = Duration::from_secs(2);
/// How long a link that is given up has to say so to the other side.
const GOODBYE: Duration = Duration::from_millis(500);
/// How often the state is looked at while nothing happens.
const LOOK: Duration = Duration::from_millis(100);
/// How often a number that moves all the time is looked at: the latency.
const SLOW_LOOK: Duration = Duration::from_secs(2);

/// After so long without a beat of the other computer it may not have sent what it should have.
const UNHEARD: Duration = Duration::from_millis(3 * jq_link::BEAT_EVERY.as_millis() as u64);
/// After so long without its backup a primary looks whether that is a primary as well.
const ALONE: Duration = Duration::from_secs(4);
/// How long a primary that stood still waits to hear whether it still leads, before it does anything.
const CATCH_UP: Duration = Duration::from_millis(500);

type Connection = Link<Message, Beat>;

/// What it needs of the rest of the program.
#[derive(Clone)]
pub struct Services {
    /// What is known of the other computer, with the key (`redundancy.json`).
    pub file: PathBuf,
    /// The folder of the copies of the primary's shows.
    pub copies: PathBuf,
    /// Opens the connection.
    pub opener: Arc<dyn Opener<Message, Beat> + Send + Sync>,
    #[cfg(test)]
    pub pretence: pulse::Pretence,
}

/// What the user asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// The role, the ports, the address and what happens without the primary.
    Set(RedundancySettings),
    /// How others see this computer; `None`: as the system calls it.
    Rename(Option<String>),
    /// On the primary: shows a code, or no more.
    ShowCode(bool),
    /// On the backup: pairs by that code.
    Pair(String),
    /// Forgets the other computer.
    Unpair,
    /// Looks for primaries on the network, or no more.
    Search(bool),
    Answer(Answer),
    /// On the backup: looks what of the show's files is in this folder, that of a show or the media folder itself.
    TryFolder(PathBuf),
    /// Takes the folder tried last, or suggested: what is missing or differs is copied there from now on.
    AcceptFolder,
    /// Has all files copied into a new folder in this one.
    CopyAll(PathBuf),
    /// Sends what was not sent since the other computer was last heard of: one of them, or all.
    SendUnsent(Option<u64>),
    DismissUnsent(Option<u64>),
    /// `by_control`: by a key, not on the page of the two computers.
    TakeOver {
        by_control: bool,
    },
    /// On the backup: the question whether it is to take over ([`Trouble::asks`]) is not asked again until something else is
    /// wrong.
    KeepWaiting,
    /// The primary that was taken over from becomes the backup of the other one.
    Join,
}

/// Opens and closes shows, which the show thread does.
pub(crate) trait Host {
    /// Opens `file`, sent by the other computer, in place of the show that is open.
    fn open(&mut self, session: &mut Option<Session>, file: ShowFile, notices: &mut Vec<Notice>);
    fn close(&mut self, session: &mut Option<Session>, notices: &mut Vec<Notice>);
}

/// What the show thread does things with.
pub(crate) struct Stage<'a> {
    pub session: &'a mut Option<Session>,
    pub host: &'a mut dyn Host,
    pub notices: &'a mut Vec<Notice>,
}

/// A message that was held back, for the user to send.
struct Kept {
    id: u64,
    at: SystemTime,
    message: HeldMessage,
}

pub(crate) struct Redundancy {
    services: Services,
    writer: Writer,
    settings_file: PathBuf,
    requests: Sender<Request>,
    /// A wake-up is on its way.
    woken: Arc<AtomicBool>,
    settings: RedundancySettings,
    file: KnownFile,
    /// This start of the program.
    run: String,
    course: Course,
    link: Option<Connection>,
    link_state: LinkState,
    retry: Option<Instant>,
    /// While it is not known whether the other one has changed places ([`known::Known::unsure`]): this one is trying to reach
    /// it as before, and since when it does that or listens.
    reaches_back: bool,
    turned: Option<Instant>,
    /// The other computer, while it is connected, and how it stands once it has said so.
    peer: Option<Peer>,
    theirs: Option<Standing>,
    /// When its show thread last did something, as far as is known here.
    heard: Option<Instant>,
    /// When the show thread last asked for news, and whether the other computer was there then.
    last_pass: Option<Instant>,
    was_met: bool,
    /// What this computer tells of itself with each heartbeat, and what it makes of the other one's.
    pulse: Arc<Pulse>,
    watching: Watching,
    tones: Tones,
    /// The other one was told what this one has room for.
    told_able: Option<Able>,
    taken: Option<Taken>,

    // Leading:
    packer: Packer,
    tracked: Option<Tracked>,
    follower: Option<Follower>,
    /// The backup's versions of the show, not older than the one here.
    newer: Option<Vec<Version>>,

    media: MediaPart,

    // As the backup:
    /// The primary was started anew, and is not followed yet.
    waiting: bool,
    offer: Option<Offer>,
    /// The show it is about to send.
    wanted: bool,
    holdup: Option<NotReady>,
    /// The user has chosen the other one's show already.
    yields: bool,
    their_settings: Option<SharedSettings>,
    /// Of [`Self::their_settings`], those that count here.
    shared: Option<SharedSettings>,
    following: Following,
    last_go: Option<LastGo>,
    last_command: Option<LastCommand>,
    /// When the last cue was started by hand, on the primary, or this computer has stood down.
    step: Option<Instant>,
    unsaved_there: bool,
    readiness: Option<Vec<NotReady>>,

    versions: OldVersions,

    unsent: Vec<Kept>,
    unsent_shown: Arc<Vec<Unsent>>,
    unsent_count: u64,
    refused: u32,
    pairing_code: Option<String>,
    pairing_error: Option<PairingError>,
    search: Option<Search>,
    /// As the primary.
    addresses: Option<Addresses>,
    /// Since when the primary waits for its backup, and what it looks for it with.
    alone: Option<Instant>,
    twins: Option<Search>,
    latency_ms: Option<u32>,
    slow_look: Option<Instant>,

    started: bool,
    /// The show view is another one since the last [`Self::poll`].
    changed: bool,
    /// Something has happened since the state was last looked at.
    touched: bool,
    looked: Option<Instant>,
    state: Arc<RedundancyState>,
}

impl Redundancy {
    pub fn new(
        services: Services,
        writer: Writer,
        settings_file: PathBuf,
        settings: RedundancySettings,
        peaks: Arc<PeakCache>,
        recent: Arc<RecentShows>,
        requests: Sender<Request>,
    ) -> Self {
        let file = KnownFile::read(services.file.clone(), writer.clone());
        let woken = Arc::new(AtomicBool::new(false));
        let packer = Packer::new(waker(&requests, &woken));
        let media = MediaPart::new(&services.copies, peaks, recent, waker(&requests, &woken));
        let course = Course::new(settings.role, file.known.term, file.known.seen_term);
        Self {
            services,
            writer,
            settings_file,
            requests,
            woken,
            settings,
            file,
            run: random_hex(8),
            course,
            link: None,
            link_state: LinkState::Off,
            retry: None,
            reaches_back: false,
            turned: None,
            peer: None,
            theirs: None,
            heard: None,
            last_pass: None,
            was_met: false,
            pulse: Arc::default(),
            watching: Watching::default(),
            tones: Tones::default(),
            told_able: None,
            taken: None,
            packer,
            tracked: None,
            follower: None,
            newer: None,
            media,
            waiting: false,
            offer: None,
            wanted: false,
            holdup: None,
            yields: false,
            their_settings: None,
            shared: None,
            following: Following::default(),
            last_go: None,
            last_command: None,
            step: None,
            unsaved_there: false,
            readiness: None,
            versions: OldVersions::default(),
            unsent: Vec::new(),
            unsent_shown: Arc::default(),
            unsent_count: 0,
            refused: 0,
            pairing_code: None,
            pairing_error: None,
            search: None,
            addresses: None,
            alone: None,
            twins: None,
            latency_ms: None,
            slow_look: None,
            started: false,
            changed: false,
            touched: true,
            looked: None,
            state: Arc::default(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.course.phase
    }

    /// The thread that calls this is the show thread, which the other computer is told of.
    pub fn follow_this_thread(&self) {
        self.pulse.waits.follow_this_thread();
        #[cfg(test)]
        self.services.pretence.lock().unwrap().waits.replace(self.pulse.waits.clone());
    }

    /// Whether [`Self::poll`] has to be called all the time.
    pub fn is_active(&self) -> bool {
        self.link.is_some() || self.search.is_some() || self.retry.is_some() || self.versions.waits()
    }

    /// Notes that a control was refused.
    pub fn refuse(&mut self) {
        self.refused = self.refused.wrapping_add(1);
        self.touched = true;
    }

    /// What is said to who asks for something that only the computer that leads does.
    pub fn refusal(&self) -> Error {
        match self.course.phase {
            Phase::StoodDown => AppError::StoodDown.into(),
            _ => AppError::IsBackup.into(),
        }
    }

    /// Whether this computer has changes of the show that the other one, which it has taken over from, has not.
    pub fn other_lacks_changes(&self, session: &Session) -> bool {
        let took_over = self.course.phase == Phase::Leading && self.settings.role == RedundancyRole::Backup;
        let has_all = self.follower.as_ref().is_some_and(|follower| follower.has(mark(session)));
        took_over && !has_all
    }

    /// Does what the other computer has told since the last call. [`Self::poll`] does so too; before a request it is for the
    /// one that may have been taken over from while its show thread stood still.
    pub fn catch_up(&mut self, stage: &mut Stage<'_>) {
        let now = Instant::now();
        let before = self.last_pass.replace(now);
        self.take_news(stage, now);
        // So long a silence may have cost it the lead. If the whole program stood still, the link has to learn it first.
        let stood = before.is_some_and(|before| now.saturating_duration_since(before) >= jq_link::SILENCE);
        if stood && self.course.phase == Phase::Leading && self.was_met {
            while self.is_out_of_touch() && now.elapsed() < CATCH_UP {
                std::thread::sleep(Duration::from_millis(1));
                self.take_news(stage, Instant::now());
            }
            self.last_pass = Some(Instant::now());
        }
        self.was_met = self.theirs.is_some();
    }

    /// Whether the other computer has not said yet how it stands now.
    fn is_out_of_touch(&self) -> bool {
        self.theirs.is_none() || self.is_unheard(Instant::now())
    }

    fn take_news(&mut self, stage: &mut Stage<'_>, now: Instant) {
        self.woken.store(false, Ordering::Relaxed);
        self.listen();
        let events = self.link.as_ref().map(Link::poll).unwrap_or_default();
        self.touched |= !events.is_empty();
        for event in events {
            self.changed |= self.hear(event, stage, now);
        }
    }

    /// Keeps the two together, for every pass of the show thread before the runner's tick. Returns whether the show view
    /// changed.
    pub fn poll(&mut self, stage: &mut Stage<'_>) -> bool {
        let now = Instant::now();
        let mut changed = false;
        if !self.started {
            self.started = true;
            changed |= self.open_last(stage);
            self.open_link(stage.notices);
        }
        if self.retry.is_some_and(|at| now >= at) {
            self.open_link(stage.notices);
        }
        self.catch_up(stage);
        self.take_turns(stage.notices, now);
        self.versions.try_again(&self.writer, now);
        self.look_around(now);
        self.look_at_output(stage.session.as_ref(), now);
        self.look_after_tone(stage.session.as_mut(), now);
        self.watch(stage, now);
        if self.waiting && is_quiet(stage.session.as_ref()) {
            changed |= self.follow(stage);
        }
        changed |= self.look_after_media(stage);
        self.settle(stage);
        changed | std::mem::take(&mut self.changed)
    }

    /// Has the open show go by which part this computer has, also one just opened and a runner just made.
    fn settle(&mut self, stage: &mut Stage<'_>) {
        self.changed |= self.go_on_as_own(stage);
        let Some(session) = stage.session.as_mut() else { return };
        self.changed |= session.note_redundancy(&self.settings, stage.notices);
        session.runner.hold_messages(!self.course.phase.leads());
        self.agree(session);
        if session.has_shared_settings() != self.shared.is_some() {
            session.share_settings(self.shared.as_ref(), stage.notices);
            self.changed = true;
        }
    }

    /// Opens what the backup had last, so that it can take over although the primary is not there.
    fn open_last(&mut self, stage: &mut Stage<'_>) -> bool {
        let Some(id) = self.file.known.last.clone().filter(|_| self.course.phase.is_backup()) else {
            return false;
        };
        if stage.session.is_some() {
            return false;
        }
        let mut failed = None;
        let found = self.copies_of(&id).into_iter().find_map(|path| match ShowFile::load(&path) {
            Ok(file) => Some(file).filter(|file| file.show.id.to_string() == id),
            Err(e) => {
                failed.get_or_insert(e);
                None
            }
        });
        let Some(file) = found else {
            stage.notices.push(match failed {
                Some(e) => Notice::ShowNotTaken { error: e.into() },
                None => {
                    let known = self.file.of(&id).and_then(|known| known.copy.as_ref());
                    let show = known.map(|name| paths::title_of(name.as_ref())).unwrap_or_default();
                    Notice::CopyGone { show }
                }
            });
            return false;
        };
        self.shared = files::read_json(&self.copy_folder(&id).join(SETTINGS));
        let media = self.media_of(&file).unwrap_or_else(|| self.place_of(&id));
        self.open_copy(file, media, stage);
        if let Some(session) = stage.session.as_ref() {
            let hash = versions::hash(&session.show().file_json());
            let term = self.course.term;
            self.file.show(&id).history.open(&hash, term, now_ms());
        }
        true
    }

    /// The files of the copy of show `id`: that written last as far as is known, then what else is in its folder, the newest
    /// first.
    fn copies_of(&self, id: &str) -> Vec<PathBuf> {
        let known = self.file.of(id).and_then(|known| known.copy.as_ref());
        let known =
            known.map(|name| copy_path(&self.services.copies, id, name)).filter(|path| path.is_file());
        let entries = std::fs::read_dir(self.copy_folder(id)).into_iter().flatten().flatten();
        let mut others: Vec<PathBuf> = entries
            .map(|entry| entry.path())
            .filter(|path| paths::has_extension(path, SHOW_FILE_EXTENSION) && !is_kept_version(path))
            .filter(|path| Some(path) != known.as_ref())
            .collect();
        others.sort_by_key(|path| std::cmp::Reverse(paths::stamp(path).and_then(|stamp| stamp.modified)));
        known.into_iter().chain(others).collect()
    }

    fn open_copy(&mut self, mut file: ShowFile, media: MediaPlace, stage: &mut Stage<'_>) {
        file.media_at = Some(media.clone());
        let told = stage.notices.len();
        stage.host.open(stage.session, file, stage.notices);
        // What it lacks is on its way, and part of the state.
        let mut i = 0;
        stage.notices.retain(|notice| {
            i += 1;
            i <= told || !matches!(notice, Notice::FileMissing { .. } | Notice::CaseMismatch { .. })
        });
        if let Some(session) = stage.session.as_mut() {
            session.become_copy(media, stage.notices);
        }
        self.settle(stage);
    }

    /// Opens the connection that the role asks for, in place of the one there is.
    fn open_link(&mut self, notices: &mut Vec<Notice>) {
        self.close_link();
        self.media.forget_fetches();
        let pulse = self.pulse.clone();
        let config = Config {
            version: env!("CARGO_PKG_VERSION").into(),
            hello: Hello {
                machine: self.file.known.machine.clone(),
                name: self.file.name(),
                run: self.run.clone(),
                term: self.course.term,
            },
            key: self.file.known.key.clone(),
            beat: Arc::new(move || pulse.beat()),
            wake: Some(Arc::new(waker(&self.requests, &self.woken))),
        };
        let opener = &self.services.opener;
        let role = if self.reaches_back { RedundancyRole::Backup } else { self.settings.role };
        let opened = match (role, &self.settings.address) {
            (RedundancyRole::Standalone, _) | (RedundancyRole::Backup, None) => {
                self.link_state = LinkState::Off;
                return;
            }
            (RedundancyRole::Primary, _) => {
                let at = std::net::SocketAddr::from(([0, 0, 0, 0], self.settings.port));
                opener.listen(at, config).map(|link| (link, LinkState::Listening))
            }
            (RedundancyRole::Backup, Some(address)) => opener
                .connect(address, self.settings.address_port, config)
                .map(|link| (link, LinkState::Connecting)),
        };
        match opened {
            Ok((link, state)) => (self.link, self.link_state) = (Some(link), state),
            Err(e) => {
                let error = Detail::text(e.to_string());
                let failed = LinkState::NotListening(error.clone());
                if self.link_state != failed {
                    notices.push(Notice::RedundancyListenFailed { port: self.settings.port, error });
                }
                self.link_state = failed;
                self.retry = Some(Instant::now() + RETRY);
            }
        }
    }

    /// Ends the connection; the goodbye goes out in the background.
    fn close_link(&mut self) {
        self.retry = None;
        self.pairing_code = None;
        self.disconnected();
        self.watching.lost = None;
        if !matches!(self.link_state, LinkState::NotListening(_)) {
            self.link_state = LinkState::Off;
        }
        if let Some(link) = self.link.take() {
            // (The port may be wanted again at once.)
            link.close();
            // (Without a thread it is dropped, which says goodbye as well as it can.)
            let _ = std::thread::Builder::new().name("jq-goodbye".into()).spawn(move || link.finish(GOODBYE));
        }
        self.touched = true;
    }

    /// Before the program ends: `done` is answered once the other computer knows of it, or cannot be told.
    pub fn finish(&mut self, done: Reply<()>) {
        let link = self.link.take();
        self.disconnected();
        (self.link_state, self.retry) = (LinkState::Off, None);
        let _ = std::thread::Builder::new().name("jq-goodbye".into()).spawn(move || {
            if let Some(link) = link {
                link.finish(GOODBYE);
            }
            let _ = done.send(Ok(()));
        });
    }

    /// What is known only while there is a connection is over.
    fn disconnected(&mut self) {
        (self.peer, self.theirs, self.follower, self.newer) = (None, None, None, None);
        (self.offer, self.wanted, self.waiting, self.readiness) = (None, false, false, None);
        (self.holdup, self.latency_ms, self.told_able) = (None, None, None);
        self.course.lost();
    }

    fn send(&self, message: Message) {
        if let Some(link) = &self.link {
            link.send(message);
        }
    }

    fn say_standing(&self) {
        self.send(Message::Standing(Standing {
            role: self.settings.role,
            leads: self.course.phase == Phase::Leading,
            follows: self.course.phase.is_backup(),
            term: self.course.term,
            port: self.settings.port,
            yields: self.yields,
            tones_swapped: self.file.known.tones_swapped,
        }));
    }

    /// Keeps the numbers of the takeovers for the next start.
    fn note_terms(&mut self) {
        let known = &mut self.file.known;
        if (known.term, known.seen_term) != (self.course.term, self.course.seen_term) {
            (known.term, known.seen_term) = (self.course.term, self.course.seen_term);
            self.file.save();
            if let Some(link) = &self.link {
                link.set_term(self.course.term);
            }
        }
    }

    fn hear(&mut self, event: Event<Message>, stage: &mut Stage<'_>, now: Instant) -> bool {
        match event {
            Event::Connected(peer) => {
                let changed = self.let_go(stage);
                self.disconnected();
                (self.link_state, self.watching.lost) = (LinkState::Connected, None);
                let known = &mut self.file.known;
                let who = (Some(peer.hello.name.clone()), Some(peer.hello.machine.clone()));
                if (&known.peer, &known.peer_machine) != (&who.0, &who.1) {
                    (known.peer, known.peer_machine) = who;
                    self.file.save();
                }
                self.peer = Some(peer);
                self.settle_role();
                self.slow_look = None;
                self.say_standing();
                return changed;
            }
            Event::Message(message) => return self.message(message, stage, now),
            Event::Lost(why) => {
                let changed = self.let_go(stage);
                self.disconnected();
                (self.link_state, self.watching.lost) = (LinkState::Lost(why), Some(why));
                return changed;
            }
            Event::Refused { why: Refusal::SameMachine, .. } => {
                // The other one is a copy of this one, or this one of it.
                self.file.known.machine = random_hex(16);
                self.file.save();
                self.open_link(stage.notices);
            }
            Event::Refused { why, .. } if self.peer.is_none() => {
                // (That is no answer to how the primary that was followed is doing: the question about it stays.)
                self.link_state = LinkState::Refused(why);
            }
            Event::Refused { .. } => {}
            Event::Unreachable(why) => self.link_state = LinkState::Unreachable(why),
            Event::Paired { key, peer } => {
                (self.file.known.key, self.file.known.peer) = (Some(key), Some(peer.hello.name));
                self.file.known.peer_machine = Some(peer.hello.machine);
                // (It may be another one.)
                self.file.known.other_able = None;
                self.file.save();
                (self.pairing_code, self.pairing_error) = (None, None);
            }
            Event::PairingFailed(why) => self.pairing_error = Some(why),
            Event::FileWanted { id, name } => {
                let path = self.file_for_backup(&name);
                if let Some(link) = &self.link {
                    link.serve(id, path);
                }
            }
            Event::FileProgress { id, bytes, .. } => self.file_comes(id, bytes),
            Event::FileDone { id, .. } => self.file_came(id, None),
            Event::FileFailed { id, error } => self.file_came(id, Some(error)),
        }
        false
    }

    fn message(&mut self, message: Message, stage: &mut Stage<'_>, now: Instant) -> bool {
        if !message.is_sane() {
            return false;
        }
        match message {
            Message::Able(able) => {
                self.take_able(Some(able));
                return false;
            }
            Message::Leaves => {
                self.take_able(None);
                return false;
            }
            Message::Renamed(name) => {
                let name = tidy_name(&name);
                if let Some(peer) = &mut self.peer {
                    peer.hello.name.clone_from(&name);
                }
                self.file.known.peer = Some(name);
                self.file.save();
                return false;
            }
            _ => {}
        }
        // From the backup, to the one that leads.
        if self.course.phase == Phase::Leading {
            match message {
                Message::Want => {
                    if let Some(follower) = &mut self.follower {
                        follower.wants = true;
                    }
                }
                Message::Follows => {
                    if let Some(follower) = &mut self.follower {
                        follower.begins = true;
                    }
                }
                Message::Compare => {
                    if let Some(follower) = &mut self.follower {
                        follower.wants_report = true;
                    }
                }
                Message::Newer(versions) => self.newer = Some(versions),
                Message::Readiness(lacks) => {
                    if let Some(follower) = &mut self.follower {
                        follower.lacks = Some(lacks);
                    }
                }
                Message::Show(sent) => return self.take_theirs(*sent, stage),
                Message::LookAgain(files) => self.look_again(files),
                Message::Join => self.make_way(stage),
                Message::Standing(theirs) => return self.met(theirs, stage, now),
                _ => {}
            }
            return false;
        }
        // What follows may go by a show that still waits for its files.
        let let_go =
            matches!(message, Message::Told(_) | Message::Begin(_) | Message::Offer(_) | Message::Give)
                && self.let_go(stage);
        match message {
            Message::Standing(theirs) => return self.met(theirs, stage, now),
            Message::Swapped if self.course.phase == Phase::StoodDown => self.join(stage),
            _ if !self.course.phase.is_backup() => {}
            Message::Offer(offer) => {
                self.offer = Some(offer);
                if self.waiting {
                    self.compare_versions(stage);
                } else {
                    return self.consider(stage) | let_go;
                }
            }
            Message::Settings(shared) => {
                self.their_settings = Some(*shared);
                if !self.waiting {
                    self.share(stage);
                    return true;
                }
            }
            Message::Show(sent) => return self.receive(*sent, stage),
            Message::Media(media) => self.take_media(*media),
            Message::Begin(report) => self.take_begin(&report, stage, now),
            Message::Told(told) => self.take_told(&told, stage, now),
            Message::Report(report) => self.take_report(&report, stage, now),
            Message::Unsaved(unsaved) => self.unsaved_there = unsaved,
            Message::Give => self.give(stage),
            _ => {}
        }
        let_go
    }

    /// The other computer has said how it stands.
    fn met(&mut self, theirs: Standing, stage: &mut Stage<'_>, now: Instant) -> bool {
        let Some(peer) = &self.peer else { return false };
        let quiet = is_quiet(stage.session.as_ref());
        let known = &mut self.file.known;
        let is_its_backup =
            (self.settings.role, theirs.role) == (RedundancyRole::Backup, RedundancyRole::Primary);
        if is_its_backup && known.tones_swapped != theirs.tones_swapped {
            known.tones_swapped = theirs.tones_swapped;
            self.file.save();
        }
        let step = self.course.met(&theirs, &peer.hello.run, quiet, now);
        self.theirs = Some(theirs);
        self.note_terms();
        self.waiting = false;
        match step {
            Step::Lead => {
                self.follower = Some(Follower::anew(self.follower.as_mut()));
                self.newer = None;
            }
            Step::Follow => return self.follow(stage),
            Step::Wait => self.waiting = true,
            Step::StandDown => {
                self.stand_down(stage, now);
                self.say_standing();
            }
            Step::Rest => self.follower = None,
        }
        false
    }

    /// Takes what the primary has offered, if it has yet.
    fn follow(&mut self, stage: &mut Stage<'_>) -> bool {
        self.waiting = false;
        self.touched = true;
        self.holdup.get_or_insert(NotReady::Show);
        self.share(stage);
        if let Some(peer) = &self.peer {
            // (By the user's choice, or as nothing runs any more.)
            if let Some(theirs) = &self.theirs {
                self.course.met(theirs, &peer.hello.run, true, Instant::now());
            }
        }
        self.offer.is_some() && self.consider(stage)
    }

    fn share(&mut self, stage: &mut Stage<'_>) {
        if self.their_settings.is_some() {
            self.shared.clone_from(&self.their_settings);
            self.keep_shared();
            if let Some(session) = stage.session.as_mut() {
                session.share_settings(self.shared.as_ref(), stage.notices);
            }
        }
    }

    /// Decides what to do with the show offered.
    fn consider(&mut self, stage: &mut Stage<'_>) -> bool {
        let (id, versions, chosen) = match self.offer.clone() {
            None => return false,
            Some(Offer::Undecided) => {
                self.holdup = Some(NotReady::Undecided);
                return false;
            }
            Some(Offer::NoShow) => {
                self.holdup = Some(NotReady::NoShow);
                // It was closed there. (A primary just started has none open yet: what there is here stays.)
                if self.course.phase != Phase::Following {
                    return false;
                }
                self.course.prepare();
                self.file.known.last = None;
                self.file.save();
                stage.host.close(stage.session, stage.notices);
                return true;
            }
            Some(Offer::Show { id, versions, chosen }) => (id, versions, chosen),
        };
        let open = stage.session.as_ref().filter(|session| session.show().id.to_string() == id);
        if open.is_none() && self.course.phase == Phase::Following {
            self.course.prepare();
        }
        self.note_own_version(open);
        let is_copy = open.is_some_and(Session::is_copy);
        let known = self.file.show(&id);
        let mine = known.history.versions();
        match relation(mine, &versions) {
            Relation::Same if is_copy => {
                known.history.take(versions);
                self.file.known.last = Some(id);
                self.file.save();
                self.send(Message::Follows);
                return false;
            }
            Relation::Same | Relation::TheirsNewer => {}
            Relation::MineNewer | Relation::Diverged if chosen || self.yields => self.keep_own(&id, stage),
            Relation::MineNewer | Relation::Diverged => {
                self.holdup = Some(NotReady::Question);
                let mine = mine.to_vec();
                self.send(Message::Newer(mine));
                return false;
            }
        }
        (self.holdup, self.wanted) = (Some(NotReady::Show), true);
        self.send(Message::Want);
        false
    }

    /// A show of this computer's own that is open is the version it has.
    fn note_own_version(&mut self, open: Option<&Session>) {
        if let Some(session) = open.filter(|session| !session.is_copy()) {
            let hash = versions::hash(&session.show().file_json());
            let term = self.course.term;
            self.file.show(&session.show().id.to_string()).history.edit(&hash, term, now_ms());
        }
    }

    /// While a primary started anew is not followed yet: tells it at once if this computer has a newer version of its show,
    /// so that its user can choose.
    fn compare_versions(&mut self, stage: &Stage<'_>) {
        let Some(Offer::Show { id, versions, chosen }) = self.offer.clone() else { return };
        let open = stage.session.as_ref().filter(|session| session.show().id.to_string() == id);
        self.note_own_version(open);
        let mine = self.file.show(&id).history.versions();
        let is_newer = matches!(relation(mine, &versions), Relation::MineNewer | Relation::Diverged);
        if is_newer && !chosen && !self.yields {
            let mine = mine.to_vec();
            self.send(Message::Newer(mine));
        }
    }

    /// This computer's version of the show `id`, as its file has it: the open one, or the copy.
    fn own_version(&self, id: &str, stage: &Stage<'_>) -> Option<(ShowFile, String)> {
        let open = stage.session.as_ref().filter(|session| session.show().id.to_string() == id);
        let file = match open {
            Some(session) => session.edited_file(),
            None => {
                let is_it = |file: &ShowFile| file.show.id.to_string() == id;
                self.copies_of(id).iter().find_map(|path| ShowFile::load(path).ok().filter(is_it))?
            }
        };
        let json = String::from_utf8(file.show.file_json()).ok()?;
        Some((file, json))
    }

    /// Keeps this computer's version of the show `id`, as the other one takes its place.
    fn keep_own(&mut self, id: &str, stage: &Stage<'_>) {
        let Some((file, json)) = self.own_version(id, stage) else { return };
        let present = self.file.of(id).and_then(|known| known.history.present());
        let number = present.map_or(0, |present| present.edits);
        let copy = copy_path(&self.services.copies, id, &file_name(&file));
        let copy = ShowFile::new(copy, file.show.clone());
        self.versions.keep(OldVersion::new([file, copy], number, json), &self.writer);
    }

    /// As the backup: sends its version, which the primary's user has chosen.
    fn give(&mut self, stage: &Stage<'_>) {
        let Some(Offer::Show { id, .. }) = self.offer.clone() else { return };
        let Some((file, json)) = self.own_version(&id, stage) else { return };
        let present = self.file.of(&id).and_then(|known| known.history.present());
        let Some(version) = present.cloned() else { return };
        if !self.waiting {
            self.holdup = Some(NotReady::Show);
        }
        self.send(Message::Show(Box::new(SentShow {
            id,
            version,
            json,
            file: file_name(&file),
            media_dir: file.media_dir().to_string_lossy().into(),
        })));
    }

    /// As the backup: goes on with the show the primary has sent.
    fn receive(&mut self, sent: SentShow, stage: &mut Stage<'_>) -> bool {
        let path = copy_path(&self.services.copies, &sent.id, &sent.file);
        let show = match Show::from_file_json(&path, &sent.json) {
            Ok(show) if show.id.to_string() == sent.id => show,
            Ok(_) => return false,
            Err(e) => {
                stage.notices.push(Notice::ShowNotTaken { error: e.into() });
                return false;
            }
        };
        self.note_their_folder(&sent);
        let waits = match self.wanted {
            true => Some((sent, show)),
            false => self.hold(sent, show, stage.session.as_ref()),
        };
        if let Some((sent, show)) = waits {
            self.go_on_with(sent, show, stage);
        }
        true
    }

    fn go_on_with(&mut self, sent: SentShow, show: Show, stage: &mut Stage<'_>) {
        let path = copy_path(&self.services.copies, &sent.id, &sent.file);
        let is_open = stage.session.as_ref().is_some_and(|session| session.show().id == show.id);
        let open_copy = stage.session.as_ref().filter(|session| is_open && session.is_copy());
        let open_copy = open_copy.map(|session| session.file_path().to_owned());
        if let Some(session) = stage.session.as_ref().filter(|session| is_open && !session.is_copy()) {
            // Its media files are found where they are here.
            self.note_original(session);
            self.file.show(&sent.id).folder = Some(session.media_dir());
        }
        let known = self.file.show(&sent.id);
        if let Some(Offer::Show { id, versions, .. }) = &mut self.offer
            && *id == sent.id
            && !versions.is_empty()
        {
            known.history.take(std::mem::take(versions));
        }
        known.history.add(sent.version.clone());
        // (An open one goes on in its file, whatever the other one's is called by now.)
        known.copy =
            open_copy.as_deref().unwrap_or(&path).file_name().map(|name| name.to_string_lossy().into_owned());
        known.used = now_ms();
        if known.folder.is_none() {
            // It was this computer's own show, which is not open any more: its files are where they were.
            known.folder = known.original_media.clone().filter(|folder| folder.is_dir());
        }
        let has_folder = known.folder.is_some();
        self.file.known.last = Some(sent.id.clone());
        self.file.save();
        self.keep_shared();
        let media = match stage.session.as_ref().filter(|session| is_open && !session.is_copy()) {
            // (What it has is used as before, until it is known whether the other one has the same.)
            Some(session) => {
                let before = session.media_place();
                let is_own =
                    |stored: &&String| own_path(stored).is_some() && before.elsewhere(stored).is_none();
                let own = session.used_files().filter(is_own).cloned().collect();
                place_with(before.dir.clone(), own)
            }
            None => self.place_of(&sent.id),
        };
        match stage.session.as_mut() {
            // (Its keeper knows it better.)
            Some(session) if is_open && session.is_copy() => {
                if !has_folder {
                    session.set_media_at(media);
                }
            }
            Some(session) if is_open => session.go_on_as_copy(path, media),
            _ => self.open_copy(ShowFile::new(path, show.clone()), media, stage),
        }
        let Some(session) = stage.session.as_mut() else { return };
        session.receive(show, sent.json.clone());
        self.tracked = Some(Tracked::received(mark(session), sent));
        if std::mem::take(&mut self.wanted) {
            self.send(Message::Follows);
        }
    }

    /// As the one that leads: takes the backup's version of the show, which the user has chosen.
    fn take_theirs(&mut self, sent: SentShow, stage: &mut Stage<'_>) -> bool {
        let Some(versions) = self.newer.take() else { return false };
        let open = stage.session.as_ref().is_some_and(|session| session.show().id.to_string() == sent.id);
        if !open {
            return false;
        }
        let show = match Show::from_file_json(std::path::Path::new(&sent.file), &sent.json) {
            Ok(show) => show,
            Err(e) => {
                stage.notices.push(Notice::ShowNotTaken { error: e.into() });
                return false;
            }
        };
        self.keep_own(&sent.id, stage);
        let history = &mut self.file.show(&sent.id).history;
        history.take(versions);
        history.add(sent.version.clone());
        self.file.save();
        if let Some(session) = stage.session.as_mut() {
            session.take_version(show, stage.notices);
            self.tracked = Some(Tracked::received(mark(session), sent));
        }
        self.follower = Some(Follower::anew(self.follower.as_mut()));
        true
    }

    /// The backup leads from now on, or the primary again.
    pub fn take_over(&mut self, by: TakenBy, stage: &mut Stage<'_>) -> Result<(), Error> {
        let now = Instant::now();
        self.changed |= self.let_go(stage);
        let Some(session) = stage.session.as_mut().filter(|_| !self.course.phase.leads()) else {
            return Err(AppError::NothingToTakeOver.into());
        };
        if by == TakenBy::Control && !self.course.control_may_take_over(now) {
            return Err(self.refusal());
        }
        self.course.take_over();
        self.note_terms();
        session.runner.hold_messages(false);
        let held = session.runner.take_held_messages();
        self.unsent.clear();
        // As long as it is heard the other one has sent them.
        if let Some(heard) = self.heard.filter(|_| self.is_unheard(now)) {
            self.unsent = self.kept(held.into_iter().filter(|held| held.at > heard), now);
            self.unsent_count += self.unsent.len() as u64;
        }
        self.show_unsent();
        session.release_controls(now);
        (self.waiting, self.holdup, self.wanted, self.offer) = (false, None, false, None);
        self.taken = Some(Taken { by, at: SystemTime::now() });
        self.say_standing();
        self.touched = true;
        Ok(())
    }

    /// The other one has taken over: this one plays on, but is not operated and sends nothing.
    fn stand_down(&mut self, stage: &mut Stage<'_>, now: Instant) {
        (self.follower, self.newer, self.taken) = (None, None, None);
        // (Until it follows, nothing the other one does is a failure.)
        (self.watching.followed, self.watching.accepts) = (false, true);
        self.unsent.clear();
        self.show_unsent();
        self.step = Some(now);
        if let Some(session) = stage.session.as_mut() {
            session.runner.hold_messages(true);
            session.runner.take_held_messages();
            session.runner.set_telling(None);
            session.release_controls(now);
        }
        if self.settings.role == RedundancyRole::Primary {
            let name = self.peer.as_ref().map(|peer| peer.hello.name.clone()).unwrap_or_default();
            stage.notices.push(Notice::StoodDown { name });
        }
    }

    /// The one that was taken over from asks to be the backup: this one is the primary from now on, which the other one
    /// connects to.
    fn make_way(&mut self, stage: &mut Stage<'_>) {
        let stood_down = self.theirs.as_ref().is_some_and(|theirs| !theirs.leads && !theirs.follows);
        if !stood_down || self.settings.role != RedundancyRole::Backup {
            return;
        }
        self.send(Message::Swapped);
        self.change_place(RedundancyRole::Primary);
        self.course.role = RedundancyRole::Primary;
        self.taken = None;
        self.store_settings();
        // (That may not get there, or too late: its user has taken over again meanwhile.)
        (self.file.known.unsure, self.reaches_back, self.turned) = (true, false, Some(Instant::now()));
        self.file.save();
        self.open_link(stage.notices);
    }

    /// While it is not known which place the other one has: listens and tries to reach it by turns, or two that listen would
    /// never meet.
    fn take_turns(&mut self, notices: &mut Vec<Notice>, now: Instant) {
        if !self.file.known.unsure || self.peer.is_some() || self.settings.address.is_none() {
            return;
        }
        if now.saturating_duration_since(*self.turned.get_or_insert(now)) >= TURN {
            (self.reaches_back, self.turned) = (!self.reaches_back, Some(now));
            self.open_link(notices);
        }
    }

    /// As the primary: follows its own addresses, and looks for the backup once that has not come for a while.
    fn look_around(&mut self, now: Instant) {
        if self.settings.role != RedundancyRole::Primary {
            (self.addresses, self.alone, self.twins) = (None, None, None);
            return;
        }
        self.addresses.get_or_insert_with(Addresses::follow);
        let known = &self.file.known;
        let waits = self.course.phase == Phase::Leading
            && self.link_state != LinkState::Connected
            && !known.unsure
            && known.key.is_some();
        if !waits {
            (self.alone, self.twins) = (None, None);
        } else if now.saturating_duration_since(*self.alone.get_or_insert(now)) >= ALONE
            && self.twins.is_none()
            && !cfg!(test)
        {
            self.twins = Search::start(self.settings.port).ok();
        }
    }

    /// The other computer, if it waits for a backup as well: only a primary answers a search.
    fn twin(&self) -> Option<String> {
        let machine = self.file.known.peer_machine.as_ref()?;
        #[cfg(not(test))]
        let found = self.twins.as_ref()?.found();
        #[cfg(test)]
        let found = self
            .alone
            .filter(|since| since.elapsed() >= ALONE)
            .map(|_| self.services.pretence.lock().unwrap().found.clone())?;
        found.into_iter().find(|found| found.machine == *machine).map(|found| found.name)
    }

    /// The two have met, so each has its place: if this one had to reach the other, that is the primary still.
    fn settle_role(&mut self) {
        if !std::mem::take(&mut self.file.known.unsure) {
            return;
        }
        self.file.save();
        if std::mem::take(&mut self.reaches_back) {
            self.change_place(RedundancyRole::Backup);
            self.course.role = RedundancyRole::Backup;
            self.store_settings();
        }
    }

    /// Takes the other role, as the other computer does, and keeps its tone.
    fn change_place(&mut self, role: RedundancyRole) {
        if self.settings.role != role {
            self.file.known.tones_swapped ^= true;
            self.file.save();
        }
        self.settings.role = role;
    }

    /// It is: this one is its backup.
    fn join(&mut self, stage: &mut Stage<'_>) {
        let (Some(peer), Some(theirs)) = (self.peer.clone(), self.theirs.clone()) else { return };
        self.change_place(RedundancyRole::Backup);
        self.settings.address = Some(peer.address);
        self.settings.address_port = theirs.port;
        self.course = Course::new(RedundancyRole::Backup, self.course.term, self.course.seen_term);
        self.yields = true;
        self.store_settings();
        self.open_link(stage.notices);
    }

    /// The folder of the copy of the show `id`.
    fn copy_folder(&self, id: &str) -> PathBuf {
        copy_folder(&self.services.copies, id)
    }

    /// Writes the primary's settings beside the copy, for a start without it.
    fn keep_shared(&self) {
        let (Some(id), Some(shared)) = (&self.file.known.last, &self.shared) else { return };
        let (path, shared) = (self.copy_folder(id).join(SETTINGS), shared.clone());
        self.writer.submit(Some(writer::Key::new(path.clone(), "shared")), move || {
            let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string());
            written
                .and_then(|()| files::write_json(&path, &shared))
                .map_err(|error| Notice::RedundancyNotSaved { error: error.into() })
        });
    }

    /// Writes the settings of the redundancy and nothing else to the settings file.
    fn store_settings(&self) {
        let (path, settings) = (self.settings_file.clone(), self.settings.clone());
        let key = writer::Key::new(path.clone(), "redundancy");
        self.writer.submit(Some(key), move || {
            settings.save(&path).map_err(|e| Notice::SettingsNotSaved { error: e.to_string().into() })
        });
    }

    /// Does what the user asks for.
    pub fn call(&mut self, call: Call, stage: &mut Stage<'_>) -> Result<(), Error> {
        self.touched = true;
        match call {
            Call::Set(settings) => return self.set(settings, stage),
            Call::Rename(name) => {
                self.file.known.name =
                    name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
                self.file.save();
                // (Over the link there is: it is not cut for a name.)
                let name = self.file.name();
                if let Some(link) = &self.link {
                    link.set_name(name.clone());
                }
                self.send(Message::Renamed(name));
            }
            Call::ShowCode(show) => {
                let primary = self.settings.role == RedundancyRole::Primary;
                let link = self.link.as_ref().filter(|_| primary).ok_or(AppError::NoPeer)?;
                self.pairing_error = None;
                self.pairing_code = show.then(|| link.start_pairing());
                if !show {
                    link.stop_pairing();
                }
            }
            Call::Pair(code) => {
                let backup = self.settings.role == RedundancyRole::Backup;
                let link = self.link.as_ref().filter(|_| backup).ok_or(AppError::RedundancyAddress)?;
                self.pairing_error = None;
                link.pair(&code);
            }
            Call::Unpair => {
                self.send(Message::Leaves);
                let known = &mut self.file.known;
                (known.key, known.peer, known.peer_machine, known.other_able) = (None, None, None, None);
                (known.unsure, known.tones_swapped, self.reaches_back) = (false, false, false);
                self.file.save();
                self.open_link(stage.notices);
            }
            Call::Search(search) => {
                self.search = match search {
                    true => {
                        let port = self.settings.address_port;
                        Some(Search::start(port).map_err(|e| Error::from(e.to_string()))?)
                    }
                    false => None,
                };
            }
            Call::Answer(Answer::Mine) => {
                if self.newer.take().is_some() {
                    self.follower = Some(Follower::chosen(self.follower.as_mut()));
                }
            }
            Call::Answer(Answer::Theirs) => {
                if self.newer.is_some() {
                    self.send(Message::Give);
                }
            }
            Call::Answer(Answer::Follow) => {
                if self.waiting {
                    self.follow(stage);
                }
            }
            Call::TryFolder(folder) => return self.try_folder(folder, stage.session.as_ref()),
            Call::AcceptFolder => return self.accept_folder(stage.session.as_ref()),
            Call::CopyAll(dir) => return self.copy_all(dir, stage.session.as_ref()),
            Call::SendUnsent(which) => self.send_unsent(which, stage),
            Call::DismissUnsent(which) => {
                self.unsent.retain(|kept| which.is_some_and(|id| kept.id != id));
                self.show_unsent();
            }
            Call::TakeOver { by_control } => {
                let by = if by_control { TakenBy::Control } else { TakenBy::User };
                return self.take_over(by, stage);
            }
            Call::KeepWaiting => self.keep_waiting(),
            Call::Join => {
                let leads = self.theirs.as_ref().is_some_and(|theirs| theirs.leads);
                if self.course.phase != Phase::StoodDown || !leads {
                    return Err(AppError::NoPeer.into());
                }
                self.send(Message::Join);
            }
        }
        Ok(())
    }

    fn set(&mut self, mut settings: RedundancySettings, stage: &mut Stage<'_>) -> Result<(), Error> {
        if settings.port == 0 || settings.address_port == 0 {
            return Err(AppError::RedundancyPort.into());
        }
        settings.mend_tone()?;
        settings.address =
            settings.address.map(|address| address.trim().to_owned()).filter(|address| !address.is_empty());
        let before = std::mem::replace(&mut self.settings, settings);
        self.store_settings();
        let role = self.settings.role;
        if role != before.role {
            self.course = Course::new(role, self.course.term, self.course.seen_term);
            // (The user has said anew which is which.)
            self.file.known.tones_swapped = false;
            self.file.save();
            (self.shared, self.their_settings) = (None, None);
            (self.last_go, self.last_command, self.taken, self.step) = (None, None, None, None);
            self.send(Message::Leaves);
            self.take_able(None);
            self.forget_watching();
            self.tones = Tones::at_once();
            (self.yields, self.unsaved_there, self.heard) = (false, false, None);
            // (Which a backup may be made with, while the page still searches.)
            self.search = self.search.take().filter(|_| role == RedundancyRole::Backup);
            self.unsent.clear();
            self.show_unsent();
            if let Some(session) = stage.session.as_mut() {
                session.runner.set_telling(None);
                session.runner.take_held_messages();
                session.release_controls(Instant::now());
            }
        }
        let link = |of: &RedundancySettings| match of.role {
            RedundancyRole::Standalone => (of.role, None, 0),
            RedundancyRole::Primary => (of.role, None, of.port),
            RedundancyRole::Backup => (of.role, of.address.clone(), of.address_port),
        };
        if link(&before) != link(&self.settings) {
            (self.file.known.unsure, self.reaches_back) = (false, false);
            self.file.save();
            self.open_link(stage.notices);
        }
        self.settle(stage);
        Ok(())
    }

    /// Messages that were held back, with the numbers they get in the list of what was not sent.
    fn kept(&self, held: impl Iterator<Item = HeldMessage>, now: Instant) -> Vec<Kept> {
        let today = SystemTime::now();
        let kept = |(id, message): (u64, HeldMessage)| Kept {
            id,
            at: today - now.saturating_duration_since(message.at),
            message,
        };
        (self.unsent_count + 1..).zip(held).map(kept).collect()
    }

    /// On a backup that hears nothing of the primary: lists what has not been sent so far.
    fn look_at_held(&mut self, session: Option<&Session>, now: Instant) {
        if !self.course.phase.is_backup() {
            return;
        }
        let heard = self.heard.filter(|_| self.is_unheard(now));
        let held = session.into_iter().flat_map(|session| session.runner.held_messages());
        let missed = held.filter(|held| heard.is_some_and(|heard| held.at > heard));
        let missed: Vec<&HeldMessage> = missed.collect();
        let last = self.unsent.last().map(|kept| kept.message.at);
        if (missed.len(), missed.last().map(|held| held.at)) != (self.unsent.len(), last) {
            self.unsent = self.kept(missed.into_iter().cloned(), now);
            self.show_unsent();
        }
    }

    /// The cues whose messages were held back since the last step of the show.
    fn held(&self, session: Option<&Session>) -> Vec<CueId> {
        if self.course.phase.leads() {
            return Vec::new();
        }
        let held = session.into_iter().flat_map(|session| session.runner.held_messages());
        let mut cues: Vec<CueId> = Vec::new();
        for held in held.filter(|held| self.step.is_none_or(|step| held.at >= step)) {
            if !cues.contains(&held.cue) {
                cues.push(held.cue);
            }
        }
        cues
    }

    /// Sends one of what was not sent, or all; what cannot be stays, with why.
    fn send_unsent(&mut self, which: Option<u64>, stage: &mut Stage<'_>) {
        let Some(session) = stage.session.as_mut().filter(|_| self.course.phase.leads()) else { return };
        self.unsent.retain_mut(|kept| {
            if which.is_some_and(|id| kept.id != id) {
                return true;
            }
            kept.message.problem = session.runner.send_held(&kept.message).err();
            kept.message.problem.is_some()
        });
        self.show_unsent();
    }

    fn show_unsent(&mut self) {
        let shown = |kept: &Kept| Unsent {
            id: kept.id,
            cue: kept.message.cue,
            name: kept.message.name.clone(),
            message: kept.message.message.clone(),
            at: kept.at,
            problem: kept.message.problem.clone(),
        };
        self.unsent_shown = Arc::new(self.unsent.iter().map(shown).collect());
        self.touched = true;
    }

    /// What this backup lacks to be able to take over at any moment.
    fn lacks(&mut self, session: Option<&Session>) -> Vec<NotReady> {
        if !self.course.phase.is_backup() {
            return Vec::new();
        }
        let connection = match () {
            () if self.settings.address.is_none() => Some(NotReady::NoAddress),
            () if self.file.known.key.is_none() => Some(NotReady::NotPaired),
            () if self.peer.is_none() => Some(NotReady::NotConnected),
            () if self.waiting => Some(NotReady::PlaysOn),
            () if self.newer_there() => Some(NotReady::Question),
            () => self.holdup,
        };
        let mut lacks: Vec<NotReady> = connection.into_iter().collect();
        if let Some(session) = session {
            self.media_lacks(session, &mut lacks);
            if !session.has_audio() {
                lacks.push(NotReady::NoAudio);
            }
        }
        lacks
    }

    fn newer_there(&self) -> bool {
        self.holdup == Some(NotReady::Question)
    }

    fn question(&self, session: Option<&Session>) -> Option<Question> {
        if self.waiting {
            return Some(Question::PrimaryRestarted);
        }
        let theirs = self.newer.as_ref()?;
        let known = self.file.of(&session?.show().id.to_string())?;
        let mine = known.history.versions();
        let info = |own: &[Version], other: &[Version]| VersionInfo {
            at: own.last().map_or(0, |last| last.at),
            changes: changes_since(own, other),
        };
        Some(Question::Version {
            mine: info(mine, theirs),
            theirs: info(theirs, mine),
            diverged: relation(mine, theirs) == Relation::Diverged,
        })
    }

    /// How the two stand, for a frontend; tells the primary what this backup lacks.
    pub fn state(&mut self, session: Option<&Session>) -> &Arc<RedundancyState> {
        let now = Instant::now();
        let due = |last: Option<Instant>, every| {
            last.is_none_or(|last| now.saturating_duration_since(last) >= every)
        };
        if !self.touched && !due(self.looked, LOOK) {
            return &self.state;
        }
        (self.touched, self.looked) = (false, Some(now));
        self.look_at_held(session, now);
        if due(self.slow_look, SLOW_LOOK) && self.settings.role != RedundancyRole::Standalone {
            let clock = self.link.as_ref().and_then(Link::clock);
            self.latency_ms = clock.map(|clock| (clock.rtt.as_secs_f64() * 500.0).round() as u32);
            // (Soon after connecting there is none yet.)
            self.slow_look = (self.peer.is_none() || clock.is_some()).then_some(now);
        }
        if self.link.as_ref().is_some_and(|link| !link.is_pairing()) {
            self.pairing_code = None;
        }
        let lacks = self.lacks(session);
        // (Before it is known how the other one stands, neither is whether this one plays on.)
        if self.theirs.is_some() && self.course.phase.is_backup() && self.readiness.as_ref() != Some(&lacks) {
            self.send(Message::Readiness(lacks.clone()));
            self.readiness = Some(lacks.clone());
        }
        let media = session.and_then(|session| self.media_copy(session));
        let peer = self.file.known.peer.clone().map(|name| PeerState {
            name,
            address: self.peer.as_ref().map(|peer| peer.address.clone()),
            latency_ms: self.latency_ms,
            leads: self.theirs.as_ref().is_some_and(|theirs| theirs.leads),
            lacks: self.follower.as_ref().and_then(|follower| follower.lacks.clone()),
            health: self.health(),
        });
        let trouble = self.trouble(session, now);
        let state = RedundancyState {
            role: self.settings.role,
            settings: self.settings.clone(),
            phase: self.course.phase,
            takeover: self.settings.takeover,
            name: self.file.name(),
            link: self.link_state.clone(),
            paired: self.file.known.key.is_some(),
            peer,
            lacks,
            question: self.question(session),
            trouble,
            tone: self.tone(session),
            pilot: self.pilot(session),
            tones_swapped: self.file.known.tones_swapped,
            taken: self.taken,
            together: self.together(),
            limits: self.limits(session),
            media,
            unsent: self.unsent_shown.clone(),
            held: self.held(session),
            last_go: self.last_go,
            last_command: self.last_command,
            unsaved_there: self.unsaved_there,
            term: self.course.seen_term,
            refused: self.refused,
            addresses: self.addresses.as_ref().map(Addresses::now).unwrap_or_default(),
            port: self.settings.port,
            pairing_code: self.pairing_code.clone(),
            pairing_error: self.pairing_error.clone(),
            also_primary: self.twin(),
            found: self.search.as_ref().map(Search::found).unwrap_or_default(),
        };
        if *self.state != state {
            self.state = Arc::new(state);
        }
        &self.state
    }
}

/// Which version of which open show there is at the moment.
fn mark(session: &Session) -> Mark {
    Mark { serial: session.serial(), revision: session.revision() }
}

/// No cue runs, also none that makes no sound.
fn is_quiet(session: Option<&Session>) -> bool {
    session.is_none_or(|session| session.runner.is_idle() && session.runner.running_roots().is_empty())
}

fn file_name(file: &ShowFile) -> String {
    file.path.file_name().unwrap_or_default().to_string_lossy().into()
}

/// Now, in ms since 1970.
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

/// Wakes the show thread, once until it has looked.
fn waker(requests: &Sender<Request>, woken: &Arc<AtomicBool>) -> impl Fn() + Send + Sync + 'static {
    let (requests, woken) = (requests.clone(), woken.clone());
    move || {
        if !woken.swap(true, Ordering::Relaxed) {
            let _ = requests.send(Request::LinkNews);
        }
    }
}
