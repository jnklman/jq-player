//! On the backup: brings the media folder that the user has confirmed to what the primary's show needs, and keeps it
//! there. A thread of its own looks at the files, reads them, copies and moves them; what needs the connection or the
//! show it asks the show thread for ([`Wish`]).
//!
//! Nothing is ever deleted: a file that differs is moved to a folder of its own once the right one is there, whole and
//! checked, under a hidden name beside its place. Nothing outside the media folder is written, moved or removed
//! ([`Writes`]): what this computer has there of the show itself is used if it holds the same as the primary's. Otherwise
//! the primary's comes into the folder for those from outside, and is used from there.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jq_core::free_space;
use jq_i18n::Detail;
use jq_link::FileError;
use jq_show::MediaPlace;
use jq_show::paths::{self, CopyError};

use super::folder::{Index, REPLACED, own_path, place_with};
use super::hashes::{Hashes, NoHash, Pace, copy_checked};
use super::writes::Writes;
use super::{ContentHash, Media};

/// How many files are asked for at a time.
const AT_ONCE: usize = 4;
/// How soon what has failed is tried again.
const RETRY: Duration = Duration::from_secs(10);
/// How soon it is asked again whether a file is free.
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// How often it is looked whether the folder is there.
const FOLDER_LOOK: Duration = Duration::from_secs(5);

/// What the show thread tells.
#[derive(Debug)]
pub enum Order {
    Files(Media),
    /// These are needed first; the number comes back in [`Status::first`].
    First(u64, Vec<String>),
    /// Files may have changed on the disk.
    Look,
    Came(String, ContentHash),
    Failed(String, ContentHash, FileError),
    /// The connection is another one: nothing is on its way any more.
    Forgotten,
    /// Whether the file at this path may be replaced now.
    Free(PathBuf, bool),
    /// The other thread has read this one.
    Read(PathBuf, Result<(), NoHash>),
    End,
}

/// What the show thread is to do.
#[derive(Debug, PartialEq)]
pub enum Wish {
    /// Get the file from the primary; what is at `to` was left of the same one.
    Fetch {
        stored: String,
        size: u64,
        hash: ContentHash,
        to: PathBuf,
    },
    Cancel(String),
    /// The primary is to look at the file again, as it did not come as listed.
    LookThere(String),
    /// Nobody may play from the file or hold it: is that so?
    Free(PathBuf),
    /// The file at this path is the one it should be, or nothing is to be put there any more.
    Placed(PathBuf),
    /// Where the files of the show are.
    Place(MediaPlace),
}

/// Why a file cannot be brought to its place; it is tried again.
#[derive(Clone, Debug, PartialEq)]
pub enum MediaProblem {
    /// The folder or disk here: write-protected, …
    Unwritable(Detail),
    /// The disk here is full: it has room for `free` of the `needed` bytes that are still to come.
    NoSpace { needed: u64, free: u64 },
    /// The primary cannot read it.
    Unreadable(Detail),
    /// It comes otherwise than the primary has listed it.
    Corrupt,
    /// This computer takes its name for that of another file of the show.
    SameName,
    /// Its folder here is a link to one outside the media folder, where nothing is written.
    LinkedOut,
}

/// How far the folder is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The folder is not there.
    pub gone: bool,
    /// So many files are still to come, with so many bytes.
    pub left: usize,
    pub bytes: u64,
    /// Of these, so many are there with other contents.
    pub wrong: usize,
    /// Of these, so many could not be brought to their place; one of them.
    pub failed: usize,
    pub problem: Option<(String, MediaProblem)>,
    /// So many are there, but not yet compared by what they hold.
    pub unread: usize,
    /// The number of [`Order::First`], and whether nothing of that is left to come.
    pub first: (u64, bool),
}

/// The keeper of one folder, for one show.
pub struct Keeper {
    pub show: String,
    orders: Sender<Order>,
    wishes: Receiver<Wish>,
    status: Arc<Mutex<Status>>,
    pace: Pace,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.pace.end();
        self.order(Order::End);
    }
}

impl Keeper {
    /// `has_own`: this computer has a file of the show, so that what lies outside the media folder may be its own.
    pub fn new(
        show: String,
        place: MediaPlace,
        has_own: bool,
        hashes: Arc<Hashes>,
        pace: &Pace,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (orders, queue) = mpsc::channel();
        let (wish, wishes) = mpsc::channel();
        let status = Arc::<Mutex<Status>>::default();
        let pace = pace.task();
        let work = Work {
            queue,
            reader: reader(orders.clone(), hashes.clone(), pace.clone()),
            wish,
            wake: Box::new(wake),
            status: status.clone(),
            told: Status::default(),
            writes: Writes::new(place.dir.clone()),
            place,
            has_own,
            hashes,
            pace: pace.clone(),
            files: Vec::new(),
            by_name: HashMap::new(),
            lacking: HashSet::new(),
            lacking_own: BTreeSet::new(),
            listed: false,
            first: (0, Vec::new()),
            index: None,
            swept: false,
            folder_looked: None,
        };
        if let Err(e) = std::thread::Builder::new().name("jq-media".into()).spawn(move || work.run()) {
            // The folder counts as gone.
            eprintln!("no thread for the media folder: {e}");
            status.lock().unwrap_or_else(PoisonError::into_inner).gone = true;
        }
        Self { show, orders, wishes, status, pace }
    }

    pub fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn wishes(&self) -> Vec<Wish> {
        self.wishes.try_iter().collect()
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Reads the files that are there already, to compare them, beside the copying: a large one holds up nothing.
fn reader(orders: Sender<Order>, hashes: Arc<Hashes>, pace: Pace) -> Sender<PathBuf> {
    let (paths, queue) = mpsc::channel::<PathBuf>();
    let spawned = std::thread::Builder::new().name("jq-media-read".into()).spawn(move || {
        for path in queue {
            let read = hashes.of(&path, &|bytes| pace.spend(bytes)).map(|_| ());
            if pace.is_over() || orders.send(Order::Read(path, read)).is_err() {
                return;
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("no thread to compare media files: {e}");
    }
    paths
}

#[derive(Clone, Debug, PartialEq)]
enum Stand {
    /// To be looked at.
    Unknown,
    /// It is there with its size, and may be another file; `read`: it is being compared.
    Here {
        read: bool,
    },
    Good,
    /// It has to be brought here. `other`: something else is in its place.
    Lacks {
        other: bool,
    },
    Coming {
        other: bool,
    },
    /// It is beside its place, which is not free.
    Waits {
        asked: Instant,
    },
    Failed {
        why: MediaProblem,
        at: Instant,
        other: bool,
    },
}

struct File {
    stored: String,
    size: u64,
    hash: Option<ContentHash>,
    /// Its place in the media folder, the only one that is written.
    path: PathBuf,
    /// This computer has a file of its own for it here, outside the media folder.
    own: Option<PathBuf>,
    /// That one is played, not the one at `path`.
    uses_own: bool,
    stand: Stand,
}

/// What is at a path, against what the primary has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holds {
    Nothing,
    Other,
    /// Not known yet.
    Maybe,
    Same,
}

impl File {
    /// Where it lies until it is whole and its place is free. Goes by the contents, so what is left there is always of
    /// the same file.
    fn part(&self, hash: ContentHash) -> PathBuf {
        self.path.with_file_name(format!(".jq-{hash}.part"))
    }

    fn is_settled(&self) -> bool {
        matches!(self.stand, Stand::Here { .. } | Stand::Good | Stand::Failed { .. })
    }
}

/// Whether `name` is that of a [`File::part`].
fn is_part(name: &str) -> bool {
    let hash = name.strip_prefix(".jq-").and_then(|name| name.strip_suffix(".part"));
    hash.is_some_and(|hash| hash.len() == 32 && hash.chars().all(|char| char.is_ascii_hexdigit()))
}

struct Work {
    queue: Receiver<Order>,
    reader: Sender<PathBuf>,
    wish: Sender<Wish>,
    wake: Box<dyn Fn() + Send>,
    status: Arc<Mutex<Status>>,
    told: Status,
    writes: Writes,
    /// As last told.
    place: MediaPlace,
    has_own: bool,
    hashes: Arc<Hashes>,
    pace: Pace,
    /// In the order of the show.
    files: Vec<File>,
    by_name: HashMap<String, usize>,
    /// The primary does not have them either.
    lacking: HashSet<String>,
    /// Those of them that this computer has outside the media folder.
    lacking_own: BTreeSet<String>,
    /// The primary has said what the show needs.
    listed: bool,
    first: (u64, Vec<String>),
    index: Option<Index>,
    /// Nothing is left of files that were no longer wanted while they came.
    swept: bool,
    folder_looked: Option<Instant>,
}

impl Work {
    fn run(mut self) {
        loop {
            // Orders come before the next piece of work.
            let mut orders: VecDeque<Order> = self.queue.try_iter().collect();
            if orders.is_empty() && !self.step() {
                self.tell();
                self.sweep();
                self.hashes.save();
                match self.queue.recv_timeout(self.rest()) {
                    Ok(order) => orders.push_back(order),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            for order in orders {
                if matches!(order, Order::End) {
                    self.hashes.save();
                    return;
                }
                self.take(order);
            }
            self.tell();
        }
    }

    /// Removes what is left of files on their way, once all have come.
    fn sweep(&mut self) {
        if self.swept || self.told.left > 0 || self.told.gone || self.files.is_empty() {
            return;
        }
        self.swept = true;
        for file in self.files.iter().filter(|file| file.uses_own && file.stand == Stand::Good) {
            // What came before this computer's own was the same: once the primary is not there, it would be taken for the right one.
            if file.path.symlink_metadata().is_ok() {
                let _ = self.writes.move_away(&file.path, REPLACED);
            }
        }
        let folders: HashSet<&Path> = self.files.iter().filter_map(|file| file.path.parent()).collect();
        for entry in folders.into_iter().flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten()) {
            if let Ok(entry) = entry
                && is_part(&entry.file_name().to_string_lossy())
            {
                let _ = self.writes.remove(&entry.path());
            }
        }
    }

    fn wish(&self, wish: Wish) {
        let _ = self.wish.send(wish);
        (self.wake)();
    }

    /// How long nothing is to be done by itself.
    fn rest(&self) -> Duration {
        match self.files.iter().any(|file| matches!(file.stand, Stand::Waits { .. })) {
            true => ASK_AGAIN,
            false => FOLDER_LOOK,
        }
    }

    fn take(&mut self, order: Order) {
        match order {
            Order::Files(media) if media.whole => self.take_all(media),
            Order::Files(media) => {
                for new in media.files {
                    let lacked = self.lacking.remove(&new.stored);
                    if let Some(i) = self.by_name.get(&new.stored).copied() {
                        self.expect(i, new.size, new.hash);
                        if lacked {
                            self.files[i].stand = Stand::Unknown;
                        }
                    }
                }
                for stored in media.lacking {
                    if let Some(i) = self.by_name.get(&stored).copied() {
                        self.cancel(i);
                        // What is here is better than nothing.
                        self.files[i].stand = Stand::Good;
                    }
                    self.lacking.insert(stored);
                }
                self.look_at_lacking();
            }
            Order::First(number, stored) => self.first = (number, stored),
            Order::Look => {
                self.index = None;
                for file in &mut self.files {
                    if matches!(file.stand, Stand::Here { .. } | Stand::Good | Stand::Lacks { .. })
                        && !self.lacking.contains(&file.stored)
                    {
                        file.stand = Stand::Unknown;
                    }
                }
            }
            Order::Came(stored, hash) => {
                if let Some(i) = self.coming(&stored, hash) {
                    self.check(i, hash);
                }
            }
            Order::Failed(stored, hash, error) => {
                let Some(i) = self.coming(&stored, hash) else { return };
                let (why, look) = match error {
                    FileError::Unwritable { error } => (MediaProblem::Unwritable(Detail::text(error)), false),
                    FileError::Unreadable { error } => (MediaProblem::Unreadable(Detail::text(error)), true),
                    FileError::NotOffered | FileError::Changed | FileError::Corrupt => {
                        (MediaProblem::Corrupt, true)
                    }
                };
                self.fail(i, why);
                if look {
                    self.wish(Wish::LookThere(stored));
                }
            }
            Order::Forgotten => {
                for file in &mut self.files {
                    if let Stand::Coming { other } = file.stand {
                        file.stand = Stand::Lacks { other };
                    }
                }
            }
            Order::Free(path, free) => {
                let waiting = |file: &File| file.path == path && matches!(file.stand, Stand::Waits { .. });
                if let Some(i) = self.files.iter().position(waiting)
                    && let Some(hash) = self.files[i].hash
                    && free
                {
                    self.put(i, hash, true);
                    self.wish(Wish::Placed(path));
                }
            }
            Order::Read(path, read) => {
                for file in &mut self.files {
                    let read_from = file.own.as_ref().filter(|_| file.uses_own).unwrap_or(&file.path);
                    if *read_from == path && matches!(file.stand, Stand::Here { read: true }) {
                        file.stand = match &read {
                            Err(NoHash::Unreadable(_)) => Stand::Lacks { other: true },
                            _ => Stand::Unknown,
                        };
                    }
                }
            }
            Order::End => {}
        }
    }

    /// The file that is on its way with these contents.
    fn coming(&self, stored: &str, hash: ContentHash) -> Option<usize> {
        let i = *self.by_name.get(stored)?;
        let file = &self.files[i];
        (matches!(file.stand, Stand::Coming { .. }) && file.hash == Some(hash)).then_some(i)
    }

    fn take_all(&mut self, media: Media) {
        let stored: HashSet<&String> = media.files.iter().map(|file| &file.stored).collect();
        for i in 0..self.files.len() {
            if !stored.contains(&self.files[i].stored) {
                self.cancel(i);
            }
        }
        let mut before: HashMap<String, File> =
            std::mem::take(&mut self.files).into_iter().map(|file| (file.stored.clone(), file)).collect();
        self.by_name.clear();
        let kept = place_with(self.place.dir.clone(), BTreeSet::new());
        for new in media.files {
            let path = kept.resolve(&new.stored);
            let own = own_path(&new.stored).filter(|_| self.has_own);
            let i = self.files.len();
            self.by_name.insert(new.stored.clone(), i);
            match before.remove(&new.stored).filter(|file| file.path == path) {
                Some(file) => {
                    self.files.push(file);
                    self.expect(i, new.size, new.hash);
                }
                None => self.files.push(File {
                    stored: new.stored,
                    size: new.size,
                    hash: new.hash,
                    path,
                    own,
                    uses_own: false,
                    stand: Stand::Unknown,
                }),
            }
        }
        self.lacking = media.lacking.into_iter().collect();
        self.look_at_lacking();
        self.listed = true;
        self.index = None;
    }

    /// What the primary has not either may be here: that is better than nothing.
    fn look_at_lacking(&mut self) {
        let is_there = |stored: &&String| own_path(stored).is_some_and(|path| path.is_file());
        self.lacking_own = self.lacking.iter().filter(is_there).cloned().collect();
    }

    /// Tells where the files are played from, if that is news.
    fn settle_place(&mut self) {
        if !self.listed {
            return;
        }
        let own = self.files.iter().filter(|file| file.uses_own && !self.lacking.contains(&file.stored));
        let own = own.map(|file| &file.stored).chain(&self.lacking_own).cloned().collect();
        let place = place_with(self.place.dir.clone(), own);
        if place != self.place {
            self.place = place.clone();
            self.swept = false;
            self.wish(Wish::Place(place));
        }
    }

    /// The primary has file `i` with these contents.
    fn expect(&mut self, i: usize, size: u64, hash: Option<ContentHash>) {
        let file = &self.files[i];
        if file.size == size && (hash.is_none() || file.hash == hash) {
            return;
        }
        self.cancel(i);
        let file = &mut self.files[i];
        (file.size, file.hash, file.stand) = (size, hash, Stand::Unknown);
    }

    /// File `i` is no longer wanted as it was; what has come of it goes.
    fn cancel(&mut self, i: usize) {
        let file = &self.files[i];
        if let Some(hash) = file.hash {
            match file.stand {
                Stand::Coming { .. } => self.wish(Wish::Cancel(file.stored.clone())),
                Stand::Waits { .. } => self.wish(Wish::Placed(file.path.clone())),
                _ => return,
            }
            let _ = self.writes.remove(&file.part(hash));
        }
    }

    fn fail(&mut self, i: usize, why: MediaProblem) {
        let why = match why {
            MediaProblem::Unwritable(_) => self.shortage(self.files[i].size).unwrap_or(why),
            why => why,
        };
        let file = &mut self.files[i];
        let other = matches!(file.stand, Stand::Coming { other: true } | Stand::Lacks { other: true });
        let other = other || matches!(file.stand, Stand::Waits { .. });
        file.stand = Stand::Failed { why, at: Instant::now(), other };
    }

    /// The disk has no room for `size` bytes more, beside what is on its way.
    fn shortage(&self, size: u64) -> Option<MediaProblem> {
        let sum = |of: fn(&Stand) -> bool| {
            self.files
                .iter()
                .filter(|file| of(&file.stand))
                .map(|file| file.size)
                .fold(0, u64::saturating_add)
        };
        // (Of what is on its way, some is there already: the least that can be said is said.)
        let left = |stand: &Stand| {
            matches!(stand, Stand::Lacks { .. } | Stand::Coming { .. } | Stand::Failed { .. })
        };
        let coming = sum(|stand| matches!(stand, Stand::Coming { .. }));
        let free = free_space(&self.place.dir)?;
        (free < size.saturating_add(coming)).then(|| MediaProblem::NoSpace { needed: sum(left), free })
    }

    /// Does the next thing there is to do; false: nothing, for now.
    fn step(&mut self) -> bool {
        if !self.look_for_folder() {
            return false;
        }
        let now = Instant::now();
        for i in 0..self.files.len() {
            let file = &mut self.files[i];
            match file.stand {
                Stand::Unknown => self.look(i),
                Stand::Failed { at, .. } if now.saturating_duration_since(at) >= RETRY => {
                    file.stand = Stand::Unknown;
                    self.look(i);
                }
                Stand::Waits { asked } if now.saturating_duration_since(asked) >= ASK_AGAIN => {
                    file.stand = Stand::Waits { asked: now };
                    let path = file.path.clone();
                    self.wish(Wish::Free(path));
                }
                _ => {}
            }
        }
        self.settle_place();
        // (So that it is told what is here before something large is read.)
        self.tell();
        match self.next() {
            Some((i, hash)) => {
                self.bring(i, hash);
                true
            }
            None => false,
        }
    }

    fn look_for_folder(&mut self) -> bool {
        let now = Instant::now();
        let gone = self.told.gone;
        if !gone && self.folder_looked.is_some_and(|last| now.saturating_duration_since(last) < FOLDER_LOOK) {
            return true;
        }
        self.folder_looked = Some(now);
        let there = self.place.dir.is_dir();
        if there == gone {
            // It has gone, or is back.
            for i in 0..self.files.len() {
                self.cancel_kept(i);
                self.files[i].stand = Stand::Unknown;
            }
            self.index = None;
            self.told.gone = !there;
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = self.told.clone();
            (self.wake)();
        }
        there
    }

    /// Like [`Self::cancel`], but what has come stays.
    fn cancel_kept(&self, i: usize) {
        if matches!(self.files[i].stand, Stand::Coming { .. }) {
            self.wish(Wish::Cancel(self.files[i].stored.clone()));
        }
    }

    /// Looks what there is for file `i`: this computer's own if that is the same, else what is in its place.
    fn look(&mut self, i: usize) {
        let file = &self.files[i];
        let own = file.own.as_deref().map_or(Holds::Nothing, |own| self.holds(file, own));
        let here = self.holds(file, &file.path);
        let read =
            |path: &Path| Stand::Here { read: file.hash.is_some() && self.reader.send(path.into()).is_ok() };
        let (uses_own, stand) = match (own, here) {
            (Holds::Same, _) => (true, Stand::Good),
            (_, Holds::Same) => (false, Stand::Good),
            (Holds::Maybe, _) => (true, read(file.own.as_deref().unwrap_or(&file.path))),
            (_, Holds::Maybe) => (false, read(&file.path)),
            // Until the right one is here, the other one is better than nothing.
            (Holds::Other, Holds::Nothing) => (true, Stand::Lacks { other: true }),
            (_, Holds::Other) => (false, Stand::Lacks { other: true }),
            (Holds::Nothing, Holds::Nothing) => (false, Stand::Lacks { other: false }),
        };
        (self.files[i].uses_own, self.files[i].stand) = (uses_own, stand);
    }

    fn holds(&self, file: &File, path: &Path) -> Holds {
        match paths::stamp(path) {
            None => Holds::Nothing,
            Some(stamp) if stamp.len != file.size => Holds::Other,
            Some(stamp) => match (file.hash, self.hashes.known(path, &stamp)) {
                (Some(hash), Some(is)) if hash == is => Holds::Same,
                (Some(_), Some(_)) => Holds::Other,
                (None, _) | (Some(_), None) => Holds::Maybe,
            },
        }
    }

    /// The next file to be brought here: those needed first, then in the order of the show.
    fn next(&self) -> Option<(usize, ContentHash)> {
        let mut coming = HashSet::new();
        for file in &self.files {
            if matches!(file.stand, Stand::Coming { .. } | Stand::Waits { .. }) {
                coming.extend(file.hash);
            }
        }
        let on_the_way = self.files.iter().filter(|file| matches!(file.stand, Stand::Coming { .. })).count();
        if on_the_way >= AT_ONCE {
            return None;
        }
        let first = self.first.1.iter().filter_map(|stored| self.by_name.get(stored).copied());
        let lacks = |i: &usize| {
            let file = &self.files[*i];
            // One with the same contents that is on its way is copied here once it has come.
            let hash = file.hash.filter(|hash| !coming.contains(hash))?;
            matches!(file.stand, Stand::Lacks { .. }).then_some((*i, hash))
        };
        first.chain(0..self.files.len()).find_map(|i| lacks(&i))
    }

    /// Whether the place of file `i` is taken by another file of the show, as this computer makes no difference between
    /// their names.
    fn shares_its_place(&self, i: usize) -> bool {
        let file = &self.files[i];
        let Ok(real) = paths::real_path(&file.path) else { return false };
        self.files.iter().enumerate().any(|(other, of)| {
            other != i
                && (of.size, of.hash) != (file.size, file.hash)
                && matches!(of.stand, Stand::Good | Stand::Here { .. })
                && paths::real_path(&of.path).is_ok_and(|path| path == real)
        })
    }

    /// Gets file `i` from this computer if it has it, otherwise from the primary.
    fn bring(&mut self, i: usize, hash: ContentHash) {
        let file = &self.files[i];
        let (size, part) = (file.size, file.part(hash));
        let Stand::Lacks { other } = file.stand else { return };
        // Never made anew: it may be on a drive that is not there.
        if !self.place.dir.is_dir() {
            self.folder_looked = None;
            return;
        }
        if other && self.shares_its_place(i) {
            return self.fail(i, MediaProblem::SameName);
        }
        if !self.writes.may(&part) {
            return self.fail(i, MediaProblem::LinkedOut);
        }
        if let Err(e) = self.writes.make_folder_of(&part).and_then(|()| self.writes.open_way(&part)) {
            return self.fail(i, MediaProblem::Unwritable(Detail::text(e.to_string())));
        }
        // What has come of it before takes no more room.
        let come = paths::stamp(&part).map_or(0, |stamp| stamp.len);
        if let Some(shortage) = self.shortage(size.saturating_sub(come)) {
            return self.fail(i, shortage);
        }
        let index = self.index.get_or_insert_with(|| Index::of(&self.place.dir, &self.pace));
        let path = &self.files[i].path;
        if let Some(found) = index.find(size, hash, path, &self.hashes, &self.pace) {
            match copy_checked(&self.hashes, &found, &part, hash, &self.pace) {
                Ok(true) => return self.put(i, hash, false),
                // It has changed meanwhile.
                Ok(false) | Err(CopyError::Exists(_)) => self.index = None,
                Err(_) if self.pace.is_over() => return,
                Err(e) => return self.fail(i, MediaProblem::Unwritable(e.detail())),
            }
        }
        self.files[i].stand = Stand::Coming { other };
        self.swept = false;
        let stored = self.files[i].stored.clone();
        self.wish(Wish::Fetch { stored, size, hash, to: part });
    }

    /// File `i` has come: is it the one?
    fn check(&mut self, i: usize, hash: ContentHash) {
        let part = self.files[i].part(hash);
        match self.hashes.of(&part, &|bytes| self.pace.spend(bytes)) {
            Ok((_, came)) if came == hash => self.put(i, hash, false),
            Err(NoHash::Ended) => {}
            Ok(_) | Err(NoHash::Changed | NoHash::Gone) => {
                let _ = self.writes.remove(&part);
                self.fail(i, MediaProblem::Corrupt);
                self.wish(Wish::LookThere(self.files[i].stored.clone()));
            }
            Err(NoHash::Unreadable(e)) => self.fail(i, MediaProblem::Unwritable(e)),
        }
    }

    /// Puts file `i`, which is whole beside it, in its place, as soon as that is `free`.
    fn put(&mut self, i: usize, hash: ContentHash, free: bool) {
        let path = self.files[i].path.clone();
        let part = self.files[i].part(hash);
        if let Some(stamp) = paths::stamp(&path) {
            // Another one may have put it there meanwhile: both computers may use one folder.
            let own = self.hashes.of(&path, &|bytes| self.pace.spend(bytes)).ok().map(|(_, own)| own);
            if own == Some(hash) {
                let _ = self.writes.remove(&part);
                return self.has_come(i);
            }
            if self.shares_its_place(i) {
                return self.fail(i, MediaProblem::SameName);
            }
            if !free {
                self.files[i].stand = Stand::Waits { asked: Instant::now() };
                return self.wish(Wish::Free(path));
            }
            match self.writes.move_away(&path, REPLACED) {
                Ok(moved) => {
                    if let (Some(index), true) = (&mut self.index, own.is_some()) {
                        index.add(stamp.len, moved.clone());
                    }
                    if let Err(e) = self.writes.rename(&part, &path) {
                        let _ = self.writes.rename(&moved, &path);
                        return self.fail(i, MediaProblem::Unwritable(Detail::text(e.to_string())));
                    }
                }
                Err(e) => return self.fail(i, MediaProblem::Unwritable(Detail::text(e.to_string()))),
            }
        } else if let Err(e) = self.writes.rename(&part, &path) {
            return self.fail(i, MediaProblem::Unwritable(Detail::text(e.to_string())));
        }
        if let Some(stamp) = paths::stamp(&path) {
            self.hashes.note(&path, &stamp, hash);
        }
        if let Some(index) = &mut self.index {
            index.add(self.files[i].size, path);
        }
        self.has_come(i);
        self.wish(Wish::Placed(self.files[i].path.clone()));
    }

    /// File `i` is in its place in the media folder, and is played from there.
    fn has_come(&mut self, i: usize) {
        (self.files[i].stand, self.files[i].uses_own) = (Stand::Good, false);
        self.settle_place();
    }

    fn tell(&mut self) {
        let mut status = Status { gone: self.told.gone, ..Status::default() };
        for file in &self.files {
            let other = match &file.stand {
                Stand::Good => continue,
                Stand::Unknown | Stand::Here { .. } => {
                    status.unread += 1;
                    continue;
                }
                Stand::Lacks { other } | Stand::Coming { other } => *other,
                Stand::Waits { .. } => true,
                Stand::Failed { why, other, .. } => {
                    status.failed += 1;
                    status.problem.get_or_insert_with(|| (file.stored.clone(), why.clone()));
                    *other
                }
            };
            status.left += 1;
            status.wrong += usize::from(other);
            // (What waits is here already.)
            status.bytes += if matches!(file.stand, Stand::Waits { .. }) { 0 } else { file.size };
        }
        let settled = |stored: &String| match self.by_name.get(stored) {
            Some(i) => self.files[*i].is_settled(),
            None => self.lacking.contains(stored),
        };
        status.first = (self.first.0, self.first.1.iter().all(settled));
        if status != self.told {
            self.told = status;
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = self.told.clone();
            (self.wake)();
        }
    }
}

#[cfg(test)]
mod tests {
    use jq_core::PeakCache;

    use super::super::MediaFile;
    use super::*;
    use crate::testing::tempdir;

    const PATIENCE: Duration = Duration::from_secs(20);

    /// A keeper of the folder `media`, whose primary has the files given with [`Rig::list`].
    struct Rig {
        dir: PathBuf,
        folder: PathBuf,
        keeper: Keeper,
        hashes: Arc<Hashes>,
        there: HashMap<String, Vec<u8>>,
        /// All that it wished for.
        wished: Vec<Wish>,
        /// Its files may be replaced.
        free: bool,
        marks: u64,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            Self::with(name, false)
        }

        fn with(name: &str, has_own: bool) -> Self {
            let dir = tempdir(&format!("keeper-{name}"));
            let folder = dir.join("media");
            std::fs::create_dir_all(&folder).unwrap();
            let hashes = Arc::new(Hashes::new(dir.join("hashes.json"), Arc::new(PeakCache::disabled())));
            let pace = Pace::new(jq_link::UNLIMITED);
            let keeper = Keeper::new(
                "id".into(),
                place_with(folder.clone(), BTreeSet::new()),
                has_own,
                hashes.clone(),
                &pace,
                || (),
            );
            Self {
                dir,
                folder,
                keeper,
                hashes,
                there: HashMap::new(),
                wished: Vec::new(),
                free: true,
                marks: 100,
            }
        }

        fn hash(&self, bytes: &[u8]) -> ContentHash {
            let path = self.dir.join("bytes");
            let _ = std::fs::remove_file(&path);
            std::fs::write(&path, bytes).unwrap();
            self.hashes.of(&path, &|_| true).unwrap().1
        }

        fn list(&mut self, files: &[(&str, &[u8])]) {
            let file = |(stored, bytes): &(&str, &[u8])| MediaFile {
                stored: (*stored).into(),
                size: bytes.len() as u64,
                hash: Some(self.hash(bytes)),
            };
            let media = Media {
                show: "id".into(),
                whole: true,
                files: files.iter().map(file).collect(),
                lacking: vec![],
            };
            self.there = files.iter().map(|(stored, bytes)| ((*stored).into(), bytes.to_vec())).collect();
            self.keeper.order(Order::Files(media));
        }

        /// Gives it what it asks for until its status is as `done` wants it.
        #[track_caller]
        fn until(&mut self, what: &str, done: impl Fn(&Status) -> bool) {
            let start = Instant::now();
            loop {
                for wish in self.keeper.wishes() {
                    match &wish {
                        Wish::Fetch { stored, hash, to, .. } => {
                            let wrote = std::fs::write(to, &self.there[stored]);
                            let of = (stored.clone(), *hash);
                            self.keeper.order(match wrote {
                                Ok(()) => Order::Came(of.0, of.1),
                                Err(e) => {
                                    Order::Failed(of.0, of.1, FileError::Unwritable { error: e.to_string() })
                                }
                            });
                        }
                        Wish::Free(path) => self.keeper.order(Order::Free(path.clone(), self.free)),
                        _ => {}
                    }
                    self.wished.push(wish);
                }
                let status = self.keeper.status();
                if done(&status) {
                    return;
                }
                assert!(start.elapsed() < PATIENCE, "{what}: {status:?} {:?}", self.wished);
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        #[track_caller]
        fn until_done(&mut self) {
            self.marks += 1;
            let mark = self.marks;
            self.keeper.order(Order::First(mark, Vec::new()));
            self.until("done", |status| {
                status.first.0 == mark && status.left == 0 && status.unread == 0 && !status.gone
            });
        }

        fn read(&self, name: &str) -> Vec<u8> {
            std::fs::read(self.folder.join(name)).unwrap()
        }

        /// Where the show finds the file `stored`, as last told.
        fn plays(&self, stored: &str) -> PathBuf {
            let mut places = self.wished.iter().filter_map(|wish| match wish {
                Wish::Place(place) => Some(place.clone()),
                _ => None,
            });
            let place =
                places.next_back().unwrap_or_else(|| place_with(self.folder.clone(), BTreeSet::new()));
            place.resolve(stored)
        }

        fn fetched(&self) -> usize {
            self.wished.iter().filter(|wish| matches!(wish, Wish::Fetch { .. })).count()
        }
    }

    /// Nothing is begun that cannot come whole; it goes on by itself once there is room, or less to come.
    #[test]
    fn a_full_disk_is_told() {
        let mut rig = Rig::new("full");
        let huge = 1 << 60;
        let hash = Some(rig.hash(b"huge"));
        let files = vec![MediaFile { stored: "huge.wav".into(), size: huge, hash }];
        rig.keeper.order(Order::Files(Media { show: "id".into(), whole: true, files, lacking: vec![] }));
        rig.until("it is told", |status| {
            let Some((file, MediaProblem::NoSpace { needed, free })) = &status.problem else { return false };
            file == "huge.wav" && *needed == huge && *free < huge
        });
        assert_eq!(rig.fetched(), 0);
        rig.list(&[("a.wav", b"new")]);
        rig.until_done();
    }

    #[test]
    fn a_file_in_use_is_replaced_once_it_is_free() {
        let mut rig = Rig::new("in-use");
        std::fs::write(rig.folder.join("a.wav"), b"old").unwrap();
        rig.free = false;
        rig.list(&[("a.wav", b"new")]);
        rig.until("it has come", |status| status.left == 1 && status.bytes == 0);
        let asked = |rig: &Rig| rig.wished.iter().filter(|wish| matches!(wish, Wish::Free(_))).count();
        let start = Instant::now();
        while asked(&rig) < 3 {
            rig.until("asks", |_| true);
            assert!(start.elapsed() < PATIENCE);
        }
        assert_eq!(rig.read("a.wav"), b"old");
        assert_eq!(rig.keeper.status().wrong, 1);
        rig.free = true;
        rig.until_done();
        assert_eq!(
            (rig.read("a.wav"), rig.read("jq-player-replaced/a.wav")),
            (b"new".to_vec(), b"old".to_vec())
        );
        assert_eq!(rig.fetched(), 1);
    }

    #[test]
    fn what_is_here_under_another_name_is_not_fetched() {
        let mut rig = Rig::new("local");
        std::fs::create_dir(rig.folder.join("old")).unwrap();
        std::fs::write(rig.folder.join("old/name.wav"), b"wind").unwrap();
        std::fs::write(rig.folder.join("rain.wav"), b"snow").unwrap();
        // Two exchanged, one twice, and one that has to come.
        rig.list(&[("a.wav", b"wind"), ("rain.wav", b"rain"), ("snow.wav", b"snow"), ("again.wav", b"rain")]);
        rig.until_done();
        assert_eq!(rig.fetched(), 1);
        let has = ["a.wav", "rain.wav", "snow.wav", "again.wav", "old/name.wav"].map(|name| rig.read(name));
        assert_eq!(has, [&b"wind"[..], b"rain", b"snow", b"rain", b"wind"]);
    }

    #[test]
    fn what_comes_otherwise_than_listed_is_not_taken() {
        let mut rig = Rig::new("corrupt");
        std::fs::write(rig.folder.join("a.wav"), b"old").unwrap();
        rig.list(&[("a.wav", b"new")]);
        rig.there.insert("a.wav".into(), b"bad".to_vec());
        rig.until("failed", |status| status.problem == Some(("a.wav".into(), MediaProblem::Corrupt)));
        assert_eq!((rig.read("a.wav"), rig.keeper.status().wrong), (b"old".to_vec(), 1));
        rig.until("asks there", |_| true);
        assert!(rig.wished.contains(&Wish::LookThere("a.wav".into())));
        // Listed anew, it is asked for at once.
        rig.list(&[("a.wav", b"bad")]);
        rig.until_done();
        assert_eq!(rig.read("a.wav"), b"bad");
    }

    /// As on a system that makes no difference between "Rain.wav" and "rain.wav".
    #[cfg(unix)]
    #[test]
    fn two_that_are_one_file_here_do_not_replace_each_other() {
        let mut rig = Rig::new("same-name");
        std::fs::write(rig.folder.join("Rain.wav"), b"one").unwrap();
        std::os::unix::fs::symlink("Rain.wav", rig.folder.join("rain.wav")).unwrap();
        rig.list(&[("Rain.wav", b"one"), ("rain.wav", b"two")]);
        let problem = Some(("rain.wav".to_owned(), MediaProblem::SameName));
        rig.until("failed", |status| status.problem == problem && status.unread == 0);
        assert_eq!((rig.read("Rain.wav"), rig.fetched()), (b"one".to_vec(), 0));
        // The same contents are no problem.
        rig.list(&[("Rain.wav", b"one"), ("rain.wav", b"one")]);
        rig.until_done();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_to_is_told_and_costs_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let mut rig = Rig::new("unwritable");
        std::fs::write(rig.folder.join("a.wav"), b"old").unwrap();
        let allow = |rig: &Rig, mode| {
            std::fs::set_permissions(&rig.folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(&rig, 0o555);
        if std::fs::write(rig.folder.join("test"), b"").is_ok() {
            // (Root may do anything.)
            return;
        }
        rig.list(&[("a.wav", b"new"), ("Act 1/b.wav", b"b")]);
        rig.until("failed", |status| status.failed == 2);
        assert!(matches!(rig.keeper.status().problem, Some((_, MediaProblem::Unwritable(_)))));
        assert_eq!(rig.read("a.wav"), b"old");
        allow(&rig, 0o755);
        // It is tried again by itself, after a while.
        rig.until_done();
        assert_eq!((rig.read("a.wav"), rig.read("Act 1/b.wav")), (b"new".to_vec(), b"b".to_vec()));
    }

    #[test]
    fn hostile_names_stay_in_the_folder() {
        let mut rig = Rig::new("hostile");
        let names = ["../up.wav", "/abs.wav", "C:\\x.wav", "a/../../up.wav", "\\\\server\\x.wav", "ok/a.wav"];
        let files: Vec<(&str, &[u8])> = names.iter().map(|name| (*name, name.as_bytes())).collect();
        rig.list(&files);
        rig.until_done();
        let outside = std::fs::read_dir(rig.folder.join("jq-player-outside")).unwrap().count();
        assert_eq!((outside, rig.read("ok/a.wav")), (5, b"ok/a.wav".to_vec()));
        assert!(!rig.dir.join("up.wav").exists());
    }

    /// Whatever this computer has outside the media folder may belong to other shows.
    #[test]
    fn this_computers_own_files_outside_the_folder_are_only_read() {
        let mut rig = Rig::with("own", true);
        let sounds = rig.dir.join("sounds");
        std::fs::create_dir(&sounds).unwrap();
        let stored = |name: &str| sounds.join(name).to_string_lossy().into_owned();
        let (same, other, shorter) = (stored("same.wav"), stored("other.wav"), stored("shorter.wav"));
        std::fs::write(&same, b"wind").unwrap();
        std::fs::write(&other, b"mine").unwrap();
        std::fs::write(&shorter, b"my").unwrap();
        rig.list(&[(&same, b"wind"), (&other, b"rain"), (&shorter, b"snow")]);
        rig.until_done();
        rig.until("told where", |_| true);
        assert_eq!(rig.fetched(), 2);
        assert_eq!(rig.plays(&same), sounds.join("same.wav"));
        let outside = rig.folder.join("jq-player-outside");
        for (stored, bytes) in [(&other, b"rain"), (&shorter, b"snow")] {
            let plays = rig.plays(stored);
            assert_eq!((plays.parent(), std::fs::read(&plays).unwrap()), (Some(&*outside), bytes.to_vec()));
        }
        let is_untouched = |own: &[(&String, &[u8])]| {
            assert_eq!(std::fs::read_dir(&sounds).unwrap().count(), 3);
            own.iter().for_each(|(path, bytes)| assert_eq!(std::fs::read(path).unwrap(), *bytes));
        };
        is_untouched(&[(&same, b"wind"), (&other, b"mine"), (&shorter, b"my")]);

        // One that is changed here is no longer the right one, and one that the primary has as well by now is.
        std::fs::write(&same, b"hail and more").unwrap();
        rig.list(&[(&same, b"wind"), (&other, b"mine"), (&shorter, b"snow")]);
        rig.keeper.order(Order::Look);
        rig.until_done();
        rig.until("told where", |_| true);
        assert_eq!(std::fs::read(rig.plays(&same)).unwrap(), b"wind");
        assert_eq!(rig.plays(&same).parent(), Some(&*outside));
        assert_eq!(rig.plays(&other), sounds.join("other.wav"));
        is_untouched(&[(&same, b"hail and more"), (&other, b"mine"), (&shorter, b"my")]);
        // What came for it before cannot be taken for the right one any more.
        let start = Instant::now();
        while std::fs::read_dir(&outside).unwrap().count() != 2 {
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_leads_nothing_out_of_it() {
        let mut rig = Rig::new("linked");
        let sounds = rig.dir.join("sounds");
        std::fs::create_dir(&sounds).unwrap();
        std::fs::write(sounds.join("a.wav"), b"mine").unwrap();
        std::os::unix::fs::symlink(&sounds, rig.folder.join("Act 1")).unwrap();
        std::os::unix::fs::symlink(sounds.join("a.wav"), rig.folder.join("b.wav")).unwrap();
        rig.list(&[("Act 1/a.wav", b"rain"), ("b.wav", b"snow")]);
        let problem = Some(("Act 1/a.wav".to_owned(), MediaProblem::LinkedOut));
        rig.until("failed", |status| status.problem == problem && status.left == 1);
        assert_eq!(rig.read("b.wav"), b"snow");
        assert_eq!(std::fs::read(sounds.join("a.wav")).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(&sounds).unwrap().count(), 1);
        // The same through the link is fine.
        rig.list(&[("Act 1/a.wav", b"mine")]);
        rig.until_done();
    }

    #[test]
    fn a_folder_that_goes_is_waited_for() {
        let mut rig = Rig::new("gone");
        rig.list(&[("a.wav", b"a")]);
        rig.until_done();
        let away = rig.dir.join("away");
        std::fs::rename(&rig.folder, &away).unwrap();
        rig.until("gone", |status| status.gone);
        rig.keeper.order(Order::Look);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!rig.folder.exists(), "it is not made anew");
        std::fs::rename(&away, &rig.folder).unwrap();
        rig.until_done();
        assert_eq!(rig.fetched(), 1);
    }

    #[test]
    fn what_is_needed_first_is_asked_for_first() {
        let mut rig = Rig::new("first");
        let files: Vec<(String, Vec<u8>)> =
            (0..20).map(|i| (format!("{i}.wav"), format!("{i}").into_bytes())).collect();
        rig.keeper.order(Order::First(3, vec!["19.wav".into()]));
        let files: Vec<(&str, &[u8])> =
            files.iter().map(|(name, bytes)| (name.as_str(), &bytes[..])).collect();
        rig.list(&files);
        rig.until("the first", |status| status.first == (3, true));
        assert!(
            matches!(&rig.wished[0], Wish::Fetch { stored, .. } if stored == "19.wav"),
            "{:?}",
            rig.wished
        );
        rig.until_done();
        assert!(!is_part("a.part") && is_part(".jq-0123456789abcdef0123456789abcdef.part"));
    }
}
