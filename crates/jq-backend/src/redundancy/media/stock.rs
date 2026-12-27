//! On the computer that leads: which files its show needs, how large they are and what they hold. The files are looked at
//! and read on a thread of its own.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use jq_show::paths;

use super::hashes::{Hashes, NoHash, Pace};
use super::{Media, MediaFile};
use crate::session::Session;

/// Before a file that was being written to is read again.
const AGAIN: Duration = Duration::from_millis(300);

/// The files of a show, by their stored paths.
struct List {
    show: String,
    files: Vec<(String, PathBuf)>,
    /// Those still being copied into the media folder: not there, but no reason to go on without them.
    importing: HashSet<PathBuf>,
}

enum Job {
    List(List),
    /// These are looked at again, and first.
    Look(Vec<String>),
}

pub struct Stock {
    jobs: Sender<Job>,
    /// A job waits: what is being read is put off.
    waits: Arc<AtomicBool>,
    pace: Pace,
    /// With the number of the list they are of.
    news: Receiver<(u64, Media)>,
    /// The number of the last list asked for, and of which files.
    asked: (u64, Option<(u64, u64)>),
    places: HashMap<String, PathBuf>,
    /// All that is known so far.
    all: Option<Media>,
}

impl Drop for Stock {
    fn drop(&mut self) {
        self.pace.end();
    }
}

impl Stock {
    pub fn new(hashes: Arc<Hashes>, pace: Pace, wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, queue) = mpsc::channel();
        let (tell, news) = mpsc::channel();
        let waits = Arc::<AtomicBool>::default();
        let lister = Lister {
            queue,
            waits: waits.clone(),
            hashes,
            pace: pace.clone(),
            tell: Box::new(move |number, media| {
                let told = tell.send((number, media)).is_ok();
                wake();
                told
            }),
            number: 0,
            list: List { show: String::new(), files: Vec::new(), importing: HashSet::new() },
            left: VecDeque::new(),
        };
        if let Err(e) = std::thread::Builder::new().name("jq-media-list".into()).spawn(move || lister.run()) {
            // The other computer then waits for them.
            eprintln!("no thread for the list of media files: {e}");
        }
        Self { jobs, waits, pace, news, asked: (0, None), places: HashMap::new(), all: None }
    }

    fn give(&self, job: Job) {
        self.waits.store(true, Ordering::Relaxed);
        let _ = self.jobs.send(job);
    }

    /// Has the files of the open show listed if they, or what they hold, may have changed.
    pub fn follow(&mut self, session: &Session) {
        let of = (session.serial(), session.media_news());
        if self.asked.1 == Some(of) {
            return;
        }
        let place = session.media_place();
        let mut seen = HashSet::new();
        let used = session.used_files().filter(|stored| seen.insert(*stored));
        let files: Vec<_> = used.map(|stored| (stored.clone(), place.resolve(stored))).collect();
        self.places = files.iter().cloned().collect();
        self.asked = (self.asked.0 + 1, Some(of));
        let importing = session.importing_paths();
        self.give(Job::List(List { show: session.show().id.to_string(), files, importing }));
    }

    /// The other computer got something else than was listed.
    pub fn look_again(&self, stored: Vec<String>) {
        self.give(Job::Look(stored));
    }

    /// All that is known of the open show's files.
    pub fn all(&self) -> Option<&Media> {
        self.all.as_ref()
    }

    /// What was found out since the last call.
    pub fn take(&mut self) -> Vec<Media> {
        let mut news = Vec::new();
        let latest = self.asked.0;
        for (_, media) in self.news.try_iter().filter(|(number, _)| *number == latest) {
            match &mut self.all {
                Some(all) if !media.whole => all.update(&media),
                all => *all = Some(media.clone()),
            }
            news.push(media);
        }
        news
    }

    /// Where the file is that the other computer asks for by `name`: only one of the show's.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.places.get(name).cloned()
    }
}

struct Lister {
    queue: Receiver<Job>,
    waits: Arc<AtomicBool>,
    hashes: Arc<Hashes>,
    pace: Pace,
    tell: Box<dyn Fn(u64, Media) -> bool + Send>,
    /// Of the present list, from 1.
    number: u64,
    list: List,
    /// Those not read yet, by their place in the list.
    left: VecDeque<usize>,
}

impl Lister {
    fn run(mut self) {
        loop {
            let job = match self.queue.try_recv() {
                Ok(job) => job,
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) if self.left.is_empty() => {
                    self.hashes.save();
                    let Ok(job) = self.queue.recv() else { return };
                    job
                }
                Err(TryRecvError::Empty) => {
                    self.waits.store(false, Ordering::Relaxed);
                    if !self.read_next() {
                        return;
                    }
                    continue;
                }
            };
            let told = match job {
                Job::List(list) => self.take(list),
                Job::Look(stored) => self.look(&stored),
            };
            if !told {
                return;
            }
        }
    }

    fn take(&mut self, list: List) -> bool {
        (self.number, self.list) = (self.number + 1, list);
        self.left.clear();
        let mut media = Media { show: self.list.show.clone(), whole: true, ..Media::default() };
        for (i, (stored, path)) in self.list.files.iter().enumerate() {
            match self.known(path) {
                None if self.list.importing.contains(path) => {}
                None => media.lacking.push(stored.clone()),
                Some((size, hash)) => {
                    if hash.is_none() {
                        self.left.push_back(i);
                    }
                    media.files.push(MediaFile { stored: stored.clone(), size, hash });
                }
            }
        }
        (self.tell)(self.number, media)
    }

    fn known(&self, path: &std::path::Path) -> Option<(u64, Option<super::ContentHash>)> {
        let stamp = paths::stamp(path)?;
        Some((stamp.len, self.hashes.known(path, &stamp)))
    }

    fn look(&mut self, wanted: &[String]) -> bool {
        for (i, (stored, path)) in self.list.files.iter().enumerate().rev() {
            if !wanted.contains(stored) {
                continue;
            }
            self.left.retain(|left| *left != i);
            match self.known(path) {
                Some((_, None)) => self.left.push_front(i),
                known => {
                    let known = known.and_then(|(size, hash)| Some((size, hash?)));
                    if !self.tell_of(stored, known) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Tells of one file; `None`: it is not there.
    fn tell_of(&self, stored: &str, known: Option<(u64, super::ContentHash)>) -> bool {
        let mut media = Media { show: self.list.show.clone(), ..Media::default() };
        match known {
            Some((size, hash)) => {
                media.files.push(MediaFile { stored: stored.to_owned(), size, hash: Some(hash) });
            }
            None => media.lacking.push(stored.to_owned()),
        }
        (self.tell)(self.number, media)
    }

    /// Reads one file; false: it is over.
    fn read_next(&mut self) -> bool {
        let Some(i) = self.left.pop_front() else { return true };
        let (stored, path) = &self.list.files[i];
        let read = |bytes| self.pace.spend(bytes) && !self.waits.load(Ordering::Relaxed);
        match self.hashes.of(path, &read) {
            Ok((stamp, hash)) => return self.tell_of(stored, Some((stamp.len, hash))),
            Err(NoHash::Ended) => self.left.push_front(i),
            Err(NoHash::Changed) => {
                self.left.push_back(i);
                std::thread::sleep(AGAIN);
            }
            // The other computer cannot have it either.
            Err(NoHash::Gone | NoHash::Unreadable(_)) => return self.tell_of(stored, None),
        }
        !self.pace.is_over()
    }
}
