//! The transfer of files, over a connection of its own on which either side asks and gives. A file is asked for by a
//! name, which only the giving side's owner turns into a path (`Link::serve`), and written to a path only the asking
//! side's owner names: neither side has a say in the other's.
//!
//! What a lost connection has cut goes on where it was: the giving side says which state of the file it reads (its size
//! and date), and only the same one is continued.

mod give;
mod take;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::clock::Stamp;
use crate::error::FileError;
use crate::state::State;
use crate::{Event, Fetch, FileId, UNLIMITED, WantedId};

pub(crate) use give::{Giver, Step};
pub(crate) use take::Taker;

/// How many files are asked for ahead, so that small ones don't wait for the way there and back.
const AHEAD: usize = 4;
/// How many a peer may ask for ahead.
const MAX_WANTED: usize = 16;
/// The longest text of an error a peer may send, in characters.
const MAX_ERROR: usize = 300;

/// The first byte of a record: what [`Record`] says, or a piece of the file being sent, after its id.
const SMALL: u8 = 0;
const DATA: u8 = 1;

/// Ids are those of the asking side.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Record {
    Want {
        id: u64,
        name: String,
        /// How much of it is there already, and of which state of the file, if that is known.
        offset: u64,
        of: Option<Version>,
    },
    Cancel {
        id: u64,
    },
    /// The pieces from `offset` on follow, then `End`.
    Start {
        id: u64,
        offset: u64,
        version: Version,
    },
    /// The hash of the pieces sent.
    End {
        id: u64,
        sha256: [u8; 32],
    },
    Fail {
        id: u64,
        error: FileError,
    },
}

/// The state of a file, as far as it can be seen without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Version {
    size: u64,
    /// In nanoseconds.
    changed: i64,
}

impl Version {
    fn of(metadata: &Metadata) -> Self {
        let changed = metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let changed = changed.and_then(|since| i64::try_from(since.as_nanos()).ok()).unwrap_or_default();
        Self { size: metadata.len(), changed }
    }
}

/// How far a file has come.
struct Partial {
    file: File,
    written: u64,
    /// Of all that is written.
    hash: Sha256,
    version: Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Waiting,
    Asked,
    /// The receiving thread has its [`Partial`].
    Arriving,
}

struct Fetching {
    id: u64,
    fetch: Fetch,
    stage: Stage,
    partial: Option<Partial>,
    /// What was there before did not fit; begin at zero.
    afresh: bool,
}

/// A file the owner gives away.
struct Ready {
    id: u64,
    path: PathBuf,
    offset: u64,
    of: Option<Version>,
}

struct Wanted {
    wanted: WantedId,
    id: u64,
    offset: u64,
    of: Option<Version>,
}

/// The connection for files.
struct Line {
    id: u64,
    closer: Box<dyn Fn() + Send>,
}

pub(crate) struct Files {
    /// Bytes per second, in each direction.
    pub rate: u64,
    line: Option<Line>,
    next_id: u64,
    fetches: VecDeque<Fetching>,
    /// Small records to be sent.
    out: VecDeque<Record>,
    /// Asked for by the peer, and not answered by the owner yet.
    wanted: Vec<Wanted>,
    ready: VecDeque<Ready>,
    /// The peer's id of the one being sent.
    giving: Option<u64>,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            rate: UNLIMITED,
            line: None,
            next_id: 0,
            fetches: VecDeque::new(),
            out: VecDeque::new(),
            wanted: Vec::new(),
            ready: VecDeque::new(),
            giving: None,
        }
    }
}

impl Files {
    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn fetch(&mut self, fetch: Fetch) -> FileId {
        let id = self.new_id();
        self.fetches.push_back(Fetching { id, fetch, stage: Stage::Waiting, partial: None, afresh: false });
        FileId(id)
    }

    /// `None`: it is not given away.
    pub fn serve(&mut self, wanted: WantedId, path: Option<PathBuf>) {
        let Some(place) = self.wanted.iter().position(|known| known.wanted == wanted) else { return };
        let Wanted { id, offset, of, .. } = self.wanted.remove(place);
        match path {
            Some(path) => self.ready.push_back(Ready { id, path, offset, of }),
            None => self.out.push_back(Record::Fail { id, error: FileError::NotOffered }),
        }
    }

    fn fetching(&mut self, id: u64) -> Option<&mut Fetching> {
        self.fetches.iter_mut().find(|fetching| fetching.id == id)
    }

    /// A connection for files is there; one from before has ended.
    pub fn connected(&mut self, closer: Box<dyn Fn() + Send>) -> u64 {
        self.disconnected();
        let id = self.new_id();
        self.line = Some(Line { id, closer });
        id
    }

    pub fn is_connected(&self, line: u64) -> bool {
        self.line.as_ref().is_some_and(|known| known.id == line)
    }

    /// Whether the sending side has something new to do on connection `line`, or nothing more at all.
    pub fn has_work(&self, line: u64) -> bool {
        let asked = self.fetches.iter().filter(|fetching| fetching.stage != Stage::Waiting).count();
        !self.is_connected(line)
            || !self.out.is_empty()
            || (self.giving.is_none() && !self.ready.is_empty())
            || (asked < AHEAD && asked < self.fetches.len())
    }

    /// The connection for files is gone. What was asked for is asked for again on the next.
    pub fn disconnected(&mut self) {
        if let Some(line) = self.line.take() {
            (line.closer)();
        }
        self.out.clear();
        self.wanted.clear();
        self.ready.clear();
        self.giving = None;
        for fetching in &mut self.fetches {
            // (Those that are arriving are put back by whoever has them.)
            if fetching.stage == Stage::Asked {
                fetching.stage = Stage::Waiting;
            }
        }
    }
}

impl<M, B> State<M, B> {
    /// Nothing more is told of it. What has come stays at [`Fetch::to`].
    pub fn cancel_fetch(&mut self, id: FileId) {
        if let Some(place) = self.files.fetches.iter().position(|fetching| fetching.id == id.0) {
            let gone = self.files.fetches.remove(place);
            if gone.is_some_and(|fetching| fetching.stage != Stage::Waiting) {
                self.files.out.push_back(Record::Cancel { id: id.0 });
            }
        }
        self.untell(|event| {
            matches!(event, Event::FileProgress { id: of, .. } | Event::FileDone { id: of, .. }
                | Event::FileFailed { id: of, .. } if *of == id)
        });
    }

    /// The connection `line` for files is gone.
    pub fn lose_line(&mut self, line: u64) {
        if self.files.is_connected(line) {
            self.files.disconnected();
            self.untell(|event| matches!(event, Event::FileWanted { .. }));
        }
    }

    fn fetch_failed(&mut self, id: u64, error: FileError) {
        self.files.fetches.retain(|fetching| fetching.id != id);
        self.untell(|event| matches!(event, Event::FileProgress { id: of, .. } if of.0 == id));
        self.tell(Event::FileFailed { id: FileId(id), error });
    }
}

/// Keeps a stream of pieces to a rate that may change at any time.
struct Pace {
    /// Bytes that went ahead of the rate.
    ahead: f64,
    at: Stamp,
}

/// A wait is no longer than this, as the rate may change meanwhile.
const LONGEST_WAIT: Duration = Duration::from_millis(500);

impl Pace {
    fn new(now: Stamp) -> Self {
        Self { ahead: 0.0, at: now }
    }

    fn passed(&mut self, bytes: usize) {
        self.ahead += bytes as f64;
    }

    /// How long to wait before the next piece.
    fn wait(&mut self, rate: u64, now: Stamp) -> Duration {
        let gone = now.since(self.at).as_secs_f64() * rate as f64;
        self.at = now;
        self.ahead = (self.ahead - gone).max(0.0);
        if rate == UNLIMITED {
            self.ahead = 0.0;
        }
        if self.ahead <= 0.0 {
            Duration::ZERO
        } else if rate == 0 {
            LONGEST_WAIT
        } else {
            Duration::from_secs_f64((self.ahead / rate as f64).clamp(0.001, LONGEST_WAIT.as_secs_f64()))
        }
    }
}
