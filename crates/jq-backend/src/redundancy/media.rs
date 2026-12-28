//! The media files of the show on the backup: the same as on the primary, in a folder that the user has confirmed once.
//!
//! The one that leads lists what its show needs (`stock`), with the hashes of the files as they become known. The backup
//! compares its folder with that and gets what it lacks (`keeper`); before a folder is confirmed nothing is written, but
//! what a folder has is told (`folder`). All reading and writing is done on threads of their own; what is here belongs to
//! the show thread.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use jq_core::PeakCache;
use jq_core::error::{AppError, Error};
use jq_link::{Fetch, FileError, FileId, UNLIMITED};
use jq_show::{Apart, MediaPlace, Show, ShowFile};
use serde::{Deserialize, Serialize};

use super::known::KnownShow;
use super::message::{Message, SentShow};
use super::state::{FolderQuestion, MediaCopy, NotReady, Phase};
use super::{Redundancy, Stage, is_quiet, waker};
use crate::recent::RecentShows;
use crate::session::Session;

mod folder;
mod hashes;
mod keeper;
mod stock;
mod writes;

pub(crate) use folder::place_but;
pub use folder::{NoFolder, Trial};
use folder::{Trying, Wanted, place_alone, place_in};
pub(super) use folder::{is_kept_version, own_path, place_with};
pub use hashes::ContentHash;
use hashes::{Hashes, Pace};
pub use keeper::MediaProblem;
use keeper::{Keeper, Order, Status, Wish};
use stock::Stock;

/// Bytes per second that are read and sent while cues run, on the computer on which they do: little for a disk that
/// plays, and enough for an hour of stereo in two minutes.
const GENTLE: u64 = 10_000_000;
/// How long a show with new files waits for them, if nothing else needs it.
const HOLD: Duration = Duration::from_secs(10);
/// How often the numbers of what is still to come change.
const PROGRESS: Duration = Duration::from_millis(500);
/// How long a cue may take to be ready for a GO before that is told.
const LOADING: Duration = Duration::from_secs(1);

/// One of the show's files on the computer that leads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFile {
    /// Its path as the show has it, by which it is asked for.
    pub stored: String,
    pub size: u64,
    /// `None`: not read yet.
    pub hash: Option<ContentHash>,
}

/// What the show needs, or what of that has changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Media {
    /// Its id.
    pub show: String,
    /// These are all, in the order of the show; otherwise the rest stays as it was.
    pub whole: bool,
    pub files: Vec<MediaFile>,
    /// Those that are not there either.
    pub lacking: Vec<String>,
}

impl Media {
    /// How many bytes all files take in a folder of their own.
    fn copied(&self) -> u64 {
        self.files.iter().map(|file| file.size).fold(0, u64::saturating_add)
    }

    /// Takes what `news` says.
    fn update(&mut self, news: &Media) {
        for new in &news.files {
            self.lacking.retain(|stored| *stored != new.stored);
            match self.files.iter_mut().find(|file| file.stored == new.stored) {
                Some(file) => file.clone_from(new),
                None => self.files.push(new.clone()),
            }
        }
        for stored in &news.lacking {
            self.files.retain(|file| file.stored != *stored);
            if !self.lacking.contains(stored) {
                self.lacking.push(stored.clone());
            }
        }
    }
}

/// A file on its way.
struct Fetching {
    stored: String,
    hash: ContentHash,
    come: u64,
}

/// A show that waits for the files it is the first to use.
struct Held {
    sent: SentShow,
    show: Show,
    since: Instant,
    /// The number of the keeper's order.
    first: u64,
}

/// The folder in use, as [`KnownShow`] will have it.
struct Chosen {
    media: PathBuf,
    original: Option<PathBuf>,
}

pub struct MediaPart {
    hashes: Arc<Hashes>,
    pace: Pace,
    recent: Arc<RecentShows>,

    // Leading:
    stock: Stock,

    // As the backup:
    /// What the primary's show needs.
    theirs: Option<Media>,
    keeper: Option<Keeper>,
    status: Status,
    fetching: HashMap<FileId, Fetching>,
    trying: Option<Trying>,
    /// How many of the files had been read on the primary when that began.
    tried_with: usize,
    /// The media folder on the primary, for the show with this id.
    there: Option<(String, String)>,
    /// A suggestion was looked for already, for the show with this id.
    suggested: Option<String>,
    /// A new folder is being made.
    making: Option<Receiver<Result<PathBuf, NoFolder>>>,
    make_error: Option<NoFolder>,
    held: Option<Held>,
    firsts: u64,
    /// The number of the last change of the files that the keeper was told of.
    looked: Option<(u64, u64)>,
    /// Files were put in their place since the session looked at them last, at that time.
    unseen: bool,
    seen: Option<Instant>,
    /// What is still to come, as told, and when.
    told: Option<(Instant, usize, u64)>,
    /// Since when the cue the playhead stands on has not been ready.
    loading: Option<Instant>,
}

impl MediaPart {
    pub fn new(
        copies: &Path,
        peaks: Arc<PeakCache>,
        recent: Arc<RecentShows>,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let hashes = Arc::new(Hashes::new(copies.join("media-hashes.json"), peaks));
        let pace = Pace::new(UNLIMITED);
        Self {
            stock: Stock::new(hashes.clone(), pace.task(), wake),
            hashes,
            pace,
            recent,
            theirs: None,
            keeper: None,
            status: Status::default(),
            fetching: HashMap::new(),
            trying: None,
            tried_with: 0,
            there: None,
            suggested: None,
            making: None,
            make_error: None,
            held: None,
            firsts: 0,
            looked: None,
            unseen: false,
            seen: None,
            told: None,
            loading: None,
        }
    }

    /// There is another connection, or none: what was on its way has to be asked for again.
    pub fn forget_fetches(&mut self) {
        self.fetching.clear();
        if let Some(keeper) = &self.keeper {
            keeper.order(Order::Forgotten);
        }
    }

    /// It is not the backup (any more), or of another show.
    fn stop(&mut self) {
        (self.keeper, self.trying, self.making, self.held) = (None, None, None, None);
        (self.theirs, self.suggested, self.make_error, self.told) = (None, None, None, None);
        (self.status, self.loading, self.looked) = (Status::default(), None, None);
        self.fetching.clear();
    }

    /// How many files of the show `id` the primary has read.
    fn hashed(&self, id: &str) -> usize {
        self.theirs(id).map_or(0, |theirs| theirs.files.iter().filter(|file| file.hash.is_some()).count())
    }

    /// Of the show `id`, as far as the primary has said so.
    fn theirs(&self, id: &str) -> Option<&Media> {
        self.theirs.as_ref().filter(|media| media.show == id)
    }
}

impl Redundancy {
    /// Where the media files of the copy of show `id` are here: in the confirmed folder, for now in the one that is
    /// suggested, or nowhere.
    pub(super) fn place_of(&mut self, id: &str) -> MediaPlace {
        if let Some(folder) = self.file.of(id).and_then(|known| known.folder.as_ref()) {
            return place_in(folder.clone());
        }
        let suggested = self.media.trying.as_ref().map(Trying::so_far).filter(|trial| trial.suggested);
        let media =
            suggested.filter(|_| self.media.suggested.as_deref() == Some(id)).and_then(|trial| trial.media);
        place_in(media.unwrap_or_else(|| self.copy_folder(id).join("media")))
    }

    /// Where the media files of the show `file`, which is being opened, are if that is not where the show says: it is a copy
    /// of another computer's, or has files that came from there.
    pub fn media_of(&self, file: &ShowFile) -> Option<MediaPlace> {
        let known = self.file.of(&file.show.id.to_string())?;
        let files = || file.show.roots().flat_map(jq_show::Cue::media_files);
        if file.path.starts_with(&self.services.copies) {
            let folder = known.folder.clone()?;
            return Some(match known.original {
                Some(_) => place_alone(folder, files()),
                None => place_in(folder),
            });
        }
        if known.original.as_ref() != Some(&file.path) {
            return None;
        }
        let own = file.media_dir();
        let folder = known.folder.clone().unwrap_or_else(|| own.clone());
        let apart: BTreeSet<String> =
            files().filter(|stored| known.apart.contains(*stored)).cloned().collect();
        match apart.is_empty() {
            true => (folder != own).then(|| folder.into()),
            false => Some(place_but(folder, apart)),
        }
    }

    /// The user has said where the media files of the open copy are.
    pub fn note_folder(&mut self, session: &Session) {
        if session.is_copy() {
            let id = session.show().id.to_string();
            self.confirm(&id, Chosen { media: session.media_dir(), original: None });
        }
    }

    fn confirm(&mut self, id: &str, chosen: Chosen) {
        let known = self.file.show(id);
        known.folder = Some(chosen.media);
        if let Some(path) = chosen.original {
            known.original.get_or_insert(path);
        }
        self.file.save();
        let media = &mut self.media;
        (media.keeper, media.trying, media.make_error) = (None, None, None);
        media.fetching.clear();
        self.touched = true;
    }

    /// Looks after the media files. For every pass of the show thread, while it is one of two.
    pub(super) fn look_after_media(&mut self, stage: &mut Stage<'_>) -> bool {
        let rate = if is_quiet(stage.session.as_ref()) { UNLIMITED } else { GENTLE };
        self.media.pace.set(rate);
        if let Some(link) = &self.link {
            link.set_file_rate(rate);
        }
        if !self.course.phase.is_backup() {
            if self.media.keeper.is_some() || self.media.theirs.is_some() || self.media.trying.is_some() {
                self.cancel_fetches();
                self.media.stop();
            }
            return false;
        }
        let mut changed = self.let_go_if_there(stage);
        let Some(session) = stage.session.as_mut().filter(|session| session.is_copy()) else {
            return changed;
        };
        let id = session.show().id.to_string();
        if self.media.keeper.as_ref().is_some_and(|keeper| keeper.show != id) {
            self.cancel_fetches();
            self.media.keeper = None;
        }
        self.take_made(&id);
        match self.file.of(&id).and_then(|known| known.folder.clone()) {
            Some(folder) => self.keep(&id, folder, session),
            None => self.suggest(&id, session),
        }
        let place = match &self.media.keeper {
            Some(_) => None,
            None => Some(self.place_of(&id)).filter(|place| *place != session.media_place()),
        };
        if let Some(place) = place {
            session.set_media_at(place);
            changed = true;
        }
        changed |= self.grant_wishes(session);
        let waits = session.runner.playhead_cue().is_some_and(|cue| !session.runner.is_armed(cue));
        self.media.loading = if waits { self.media.loading.or(Some(Instant::now())) } else { None };
        changed
    }

    /// Has the confirmed `folder` brought to what the show needs.
    fn keep(&mut self, id: &str, folder: PathBuf, session: &mut Session) {
        let news = (session.serial(), session.media_news());
        if self.media.keeper.is_none() {
            let has_own = self.file.of(id).is_some_and(|known| known.original.is_some());
            let media = &mut self.media;
            // (Perhaps it is known already what outside of it is this computer's own.)
            let before = session.media_place();
            let is_there = |outside: &jq_show::Outside| matches!(outside.which, Apart::AllBut(_));
            let is_known = has_own && before.outside.as_deref().is_some_and(is_there);
            let place = match before.dir == folder && is_known {
                true => before,
                false => place_in(folder),
            };
            session.set_media_at(place.clone());
            let wake = waker(&self.requests, &self.woken);
            let keeper = Keeper::new(id.to_owned(), place, has_own, media.hashes.clone(), &media.pace, wake);
            if let Some(theirs) = media.theirs.as_ref().filter(|theirs| theirs.show == id) {
                keeper.order(Order::Files(theirs.clone()));
            }
            (media.keeper, media.looked, media.status) = (Some(keeper), Some(news), Status::default());
        }
        if let Some(keeper) = &self.media.keeper {
            if self.media.looked != Some(news) {
                keeper.order(Order::Look);
                self.media.looked = Some(news);
            }
            self.media.status = keeper.status();
        }
    }

    /// Looks for a folder that may have the show's files, once it is known which these are.
    fn suggest(&mut self, id: &str, session: &Session) {
        self.try_again(id, session);
        let media = &mut self.media;
        if media.suggested.as_deref() == Some(id)
            || media.theirs(id).is_none_or(|media| media.files.is_empty())
        {
            return;
        }
        media.suggested = Some(id.to_owned());
        if media.trying.is_some() {
            return;
        }
        let there = media.there.as_ref().filter(|(show, _)| show == id).map(|(_, dir)| dir.clone());
        let recent = media.recent.list().into_iter().map(|show| show.path).collect();
        let Some(wanted) = wanted(media, session) else { return };
        let wake = waker(&self.requests, &self.woken);
        let (hashes, pace) = (media.hashes.clone(), &media.pace);
        let trying = Trying::suggestion(recent, there.unwrap_or_default(), wanted, hashes, pace, wake);
        media.tried_with = media.hashed(id);
        media.trying = Some(trying);
    }

    /// Tries the folder anew once the primary has read all files, if they could not all be compared before.
    fn try_again(&mut self, id: &str, session: &Session) {
        let media = &mut self.media;
        let Some(trial) = media.trying.as_ref().map(Trying::so_far) else { return };
        let hashed = media.hashed(id);
        let all = media.theirs(id).is_some_and(|theirs| theirs.files.len() == hashed);
        if trial.media.is_none() || !trial.done || !all || hashed <= media.tried_with {
            return;
        }
        let Some(wanted) = wanted(media, session) else { return };
        let wake = waker(&self.requests, &self.woken);
        media.tried_with = hashed;
        media.trying = Some(Trying::again(trial, wanted, media.hashes.clone(), &media.pace, wake));
    }

    /// Does what the keeper asks for.
    fn grant_wishes(&mut self, session: &mut Session) -> bool {
        let media = &mut self.media;
        let Some(keeper) = &media.keeper else { return false };
        let (mut placed, mut moved) = (Vec::new(), false);
        for wish in keeper.wishes() {
            match wish {
                // (Without a connection it is asked again once there is another.)
                Wish::Fetch { stored, size, hash, to } => {
                    if let Some(link) = &self.link {
                        let (name, size) = (stored.clone(), Some(size));
                        let id = link.fetch(Fetch { name, to, size, sha256: None, resume: true });
                        media.fetching.insert(id, Fetching { stored, hash, come: 0 });
                    }
                }
                Wish::Cancel(stored) => {
                    media.fetching.retain(|id, fetching| {
                        if let Some(link) = self.link.as_ref().filter(|_| fetching.stored == stored) {
                            link.cancel(*id);
                        }
                        fetching.stored != stored
                    });
                }
                Wish::LookThere(stored) => {
                    if let Some(link) = &self.link {
                        link.send(Message::LookAgain(vec![stored]));
                    }
                }
                Wish::Free(path) => {
                    let free = session.free_media(&path);
                    keeper.order(Order::Free(path, free));
                }
                Wish::Placed(path) => placed.push(path),
                Wish::Place(place) => {
                    session.set_media_at(place);
                    moved = true;
                }
            }
        }
        if !placed.is_empty() {
            session.media_placed(placed);
            media.unseen = true;
        }
        if media.unseen && media.seen.is_none_or(|seen| seen.elapsed() >= PROGRESS) {
            (media.unseen, media.seen) = (false, Some(Instant::now()));
            session.rescan_media();
        }
        moved
    }

    fn cancel_fetches(&mut self) {
        for id in std::mem::take(&mut self.media.fetching).into_keys() {
            if let Some(link) = &self.link {
                link.cancel(id);
            }
        }
    }

    /// The primary has told which files its show needs.
    pub(super) fn take_media(&mut self, news: Media) {
        let media = &mut self.media;
        if let Some(keeper) = media.keeper.as_ref().filter(|keeper| keeper.show == news.show) {
            keeper.order(Order::Files(news.clone()));
        }
        match &mut media.theirs {
            Some(theirs) if !news.whole && theirs.show == news.show => theirs.update(&news),
            theirs => *theirs = Some(news),
        }
    }

    pub(super) fn file_came(&mut self, id: FileId, error: Option<FileError>) {
        let Some(Fetching { stored, hash, .. }) = self.media.fetching.remove(&id) else { return };
        if let Some(keeper) = &self.media.keeper {
            keeper.order(match error {
                None => Order::Came(stored, hash),
                Some(error) => Order::Failed(stored, hash, error),
            });
        }
    }

    pub(super) fn file_comes(&mut self, id: FileId, come: u64) {
        if let Some(fetching) = self.media.fetching.get_mut(&id) {
            fetching.come = come;
        }
    }

    /// As the one that leads: the file that the backup asks for by `name`.
    pub(super) fn file_for_backup(&self, name: &str) -> Option<PathBuf> {
        self.media.stock.path(name).filter(|_| self.course.phase == Phase::Leading)
    }

    pub(super) fn look_again(&self, stored: Vec<String>) {
        self.media.stock.look_again(stored);
    }

    /// As the one that leads: tells the backup what the open show needs, all of it if it has not been told (`sent`).
    pub(super) fn tell_media(&mut self, session: &Session, sent: Option<&mut bool>) {
        self.media.stock.follow(session);
        let news = self.media.stock.take();
        let Some(sent) = sent else { return };
        let id = session.show().id.to_string();
        if *sent {
            news.into_iter().for_each(|media| self.send(Message::Media(Box::new(media))));
        } else if let Some(all) = self.media.stock.all().filter(|all| all.show == id) {
            self.send(Message::Media(Box::new(all.clone())));
            *sent = true;
        }
    }

    /// Of the show just sent, the media folder on the primary.
    pub(super) fn note_their_folder(&mut self, sent: &SentShow) {
        self.media.there = Some((sent.id.clone(), sent.media_dir.clone()));
    }

    /// Keeps back a show that is the first to use files not here yet, so that they come first; else gives it back.
    pub(super) fn hold(
        &mut self,
        sent: SentShow,
        show: Show,
        session: Option<&Session>,
    ) -> Option<(SentShow, Show)> {
        let media = &mut self.media;
        let held = media.held.take();
        let same = |session: &&Session| session.is_copy() && session.show().id == show.id;
        let (Some(session), Some(keeper), Phase::Following, false) =
            (session.filter(same), &media.keeper, self.course.phase, media.status.gone)
        else {
            return Some((sent, show));
        };
        let used: HashSet<&String> = session.used_files().collect();
        let files = show.roots().flat_map(jq_show::Cue::media_files);
        let new: BTreeSet<&String> = files.filter(|file| !used.contains(file)).collect();
        if new.is_empty() {
            return Some((sent, show));
        }
        media.firsts += 1;
        keeper.order(Order::First(media.firsts, new.into_iter().cloned().collect()));
        let since = held.map_or_else(Instant::now, |held| held.since);
        media.held = Some(Held { sent, show, since, first: media.firsts });
        None
    }

    /// Goes on with the show that waits, whatever is there: something came that needs it.
    pub(super) fn let_go(&mut self, stage: &mut Stage<'_>) -> bool {
        let Some(held) = self.media.held.take() else { return false };
        self.go_on_with(held.sent, held.show, stage);
        true
    }

    pub(super) fn is_holding_show(&self) -> bool {
        self.media.held.is_some()
    }

    /// The same if its files are there by now, or have taken too long.
    fn let_go_if_there(&mut self, stage: &mut Stage<'_>) -> bool {
        let Some(held) = &self.media.held else { return false };
        let there =
            self.media.keeper.as_ref().is_none_or(|keeper| keeper.status().first == (held.first, true));
        if !there && held.since.elapsed() < HOLD {
            return false;
        }
        self.let_go(stage)
    }

    /// Tries `folder` for the show's files.
    pub(super) fn try_folder(&mut self, folder: PathBuf, session: Option<&Session>) -> Result<(), Error> {
        let session = self.asked_for(session)?;
        let media = &mut self.media;
        let wanted = wanted(media, session).ok_or(AppError::NoFolderWanted)?;
        let wake = waker(&self.requests, &self.woken);
        media.make_error = None;
        media.tried_with = media.hashed(&session.show().id.to_string());
        media.trying = Some(Trying::folder(folder, wanted, media.hashes.clone(), &media.pace, wake));
        Ok(())
    }

    /// Takes the folder tried last.
    pub(super) fn accept_folder(&mut self, session: Option<&Session>) -> Result<(), Error> {
        let id = self.asked_for(session)?.show().id.to_string();
        let trial = self.media.trying.as_ref().map(Trying::so_far);
        if let Some(Trial { needed, free: Some(free), .. }) = trial.as_ref().filter(|trial| trial.is_short())
        {
            return Err(AppError::NoSpace { needed: *needed, free: *free }.into());
        }
        let chosen = trial.and_then(|trial| Some(Chosen { media: trial.media?, original: trial.original }));
        self.confirm(&id, chosen.ok_or(AppError::NoFolderWanted)?);
        Ok(())
    }

    /// Has all copied into a new folder in `dir`.
    pub(super) fn copy_all(&mut self, dir: PathBuf, session: Option<&Session>) -> Result<(), Error> {
        let show = self.asked_for(session)?.show();
        let name = show.name.clone();
        let needed = self.media.theirs(&show.id.to_string()).map_or(0, Media::copied);
        let (tell, made) = mpsc::channel();
        let wake = waker(&self.requests, &self.woken);
        (self.media.making, self.media.make_error) = (Some(made), None);
        std::thread::Builder::new()
            .name("jq-media-folder".into())
            .spawn(move || {
                let _ = tell.send(folder::make(&dir, &name, needed));
                wake();
            })
            .map_err(|e| Error::from(e.to_string()))?;
        Ok(())
    }

    fn take_made(&mut self, id: &str) {
        let made = self.media.making.as_ref().and_then(|making| making.try_recv().ok());
        match made {
            Some(Ok(media)) => self.confirm(id, Chosen { media, original: None }),
            Some(Err(e)) => (self.media.make_error, self.touched) = (Some(e), true),
            None => return,
        }
        self.media.making = None;
    }

    /// The copy whose files are asked for.
    fn asked_for<'a>(&self, session: Option<&'a Session>) -> Result<&'a Session, Error> {
        let copy = session.filter(|session| session.is_copy() && self.course.phase.is_backup());
        copy.ok_or_else(|| AppError::NoFolderWanted.into())
    }

    /// What the backup lacks of the open copy's files; adds to `lacks`.
    pub(super) fn media_lacks(&mut self, session: &Session, lacks: &mut Vec<NotReady>) {
        let id = session.show().id.to_string();
        let copy = self.media_copy(session);
        if copy.as_ref().is_some_and(|copy| copy.question.is_some()) {
            lacks.push(NotReady::Folder);
        }
        let missing = session.missing_files();
        let there =
            |stored: &&String| self.media.theirs(&id).is_none_or(|theirs| !theirs.lacking.contains(stored));
        let missing = missing.iter().filter(|stored| there(stored)).count();
        if missing > 0 {
            lacks.push(NotReady::MediaMissing(missing));
        }
        if let Some(copy) = copy.filter(|_| self.media.keeper.is_some()) {
            let status = &self.media.status;
            if status.wrong > 0 {
                lacks.push(NotReady::MediaWrong(status.wrong));
            }
            if status.failed > 0 {
                lacks.push(NotReady::MediaFailed(status.failed));
            }
            if copy.left > 0 {
                lacks.push(NotReady::MediaCopying { files: copy.left, bytes: copy.bytes });
            }
        }
        if session.is_reading_media() {
            lacks.push(NotReady::MediaUnread);
        }
        if self.media.loading.is_some_and(|since| since.elapsed() >= LOADING) {
            let missing = session.missing_files();
            let next = session.runner.playhead_cue().and_then(|cue| session.show().cue(cue));
            let mut files = next.into_iter().flat_map(jq_show::Cue::media_files);
            let mut lacking = files.by_ref().filter(|stored| missing.contains(stored)).peekable();
            // (What is missing only here is said above.)
            if lacking.peek().is_none() {
                lacks.push(NotReady::NotLoaded);
            } else if lacking.any(|stored| !there(&stored)) {
                lacks.push(NotReady::NextMissing);
            }
        }
    }

    /// How the files of the open copy stand, for a frontend.
    pub(super) fn media_copy(&mut self, session: &Session) -> Option<MediaCopy> {
        if !session.is_copy() || !self.course.phase.is_backup() {
            return None;
        }
        let id = session.show().id.to_string();
        let folder = self.file.of(&id).and_then(|known| known.folder.clone());
        let media = &mut self.media;
        let status = &media.status;
        let come: u64 = media.fetching.values().map(|fetching| fetching.come).sum();
        let now = (Instant::now(), status.left, status.bytes.saturating_sub(come));
        // (They would change all the time.)
        let (_, left, bytes) = match media.told {
            Some(told) if told.0.elapsed() < PROGRESS && (told.1 == 0) == (now.1 == 0) => told,
            _ => *media.told.insert(now),
        };
        let trial = media.trying.as_ref().map(Trying::so_far);
        let needed = media.theirs(&id).filter(|theirs| !theirs.files.is_empty());
        let question =
            needed.filter(|_| folder.is_none() || media.status.gone).map(|theirs| FolderQuestion {
                show: session.show().name.clone(),
                files: theirs.files.len(),
                bytes: theirs.copied(),
                gone: folder.clone(),
                // (One that has found nothing is none.)
                trial: trial.filter(|trial| !trial.folder.as_os_str().is_empty()),
                error: media.make_error.clone(),
            });
        let (unread, problem) = (media.status.unread, media.status.problem.clone());
        Some(MediaCopy { question, folder, left, bytes, unread, problem })
    }

    /// Has the show go on in this computer's own file of it, if it has one and leads: with the changes that came from the
    /// other one, not saved.
    pub(super) fn go_on_as_own(&mut self, stage: &mut Stage<'_>) -> bool {
        let Some(session) = stage.session.as_mut().filter(|_| self.course.phase.leads()) else {
            return false;
        };
        if !session.is_copy() {
            return false;
        }
        session.edit_media_here();
        let Some(known) = self.file.of(&session.show().id.to_string()) else { return false };
        let Some(original) = known.original.clone() else { return false };
        session.go_on_as_own(original, known.original_version);
        true
    }

    /// Notes the file of the open show if it is this computer's own.
    pub(super) fn note_original(&mut self, session: &Session) {
        let id = session.show().id.to_string();
        if session.is_copy() || !self.file.known.shows.contains_key(&id) {
            return;
        }
        let path = session.file_path();
        let known = self.file.show(&id);
        let version = known.history.present().map_or(0, |present| present.edits);
        let own = |known: &KnownShow| {
            (
                known.original.clone(),
                known.original_version,
                known.original_media.clone(),
                known.apart.clone(),
            )
        };
        let before = own(known);
        if known.original.as_deref() != Some(path) {
            known.original = Some(path.to_owned());
        }
        known.apart = session.files_apart();
        known.original_media = Some(session.media_dir());
        // Which one the file has.
        if !session.is_unsaved() {
            known.original_version = version;
        }
        if before != own(known) {
            self.file.save();
        }
    }
}

/// What a folder is tried for: the files the primary has listed, for the open show.
fn wanted(media: &MediaPart, session: &Session) -> Option<Wanted> {
    let theirs = media.theirs(&session.show().id.to_string())?.clone();
    Some(Wanted { media: theirs, media_root: session.show().media_root.clone() })
}
