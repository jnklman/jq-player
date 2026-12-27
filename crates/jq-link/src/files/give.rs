//! The sending side of the connection for files: asks for what the owner wants, and reads what it gives away.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{AHEAD, DATA, Pace, Ready, Record, SMALL, Stage, Version};
use crate::clock::Stamp;
use crate::error::FileError;
use crate::record::{MAX_RECORD, encode};
use crate::shared::Shared;

/// The size of a piece: some tenth of a second at the rate, within these.
const PIECE: std::ops::RangeInclusive<usize> = 4 << 10..=60 << 10;

/// The file being read.
struct Giving {
    id: u64,
    file: File,
    path: PathBuf,
    version: Version,
    left: u64,
    hash: Sha256,
}

pub(crate) enum Step {
    Send(Vec<u8>),
    /// Nothing for this long, unless something comes.
    Wait(Duration),
    Gone,
}

/// What is to be done without the lock.
enum Todo {
    Send(Record),
    Ask { id: u64, name: String, look_at: Option<PathBuf>, offset: u64, of: Option<Version> },
    Open(Ready),
    Read(usize),
}

pub(crate) struct Giver {
    line: u64,
    giving: Option<Giving>,
    pace: Pace,
}

impl Giver {
    pub fn new(line: u64, now: Stamp) -> Self {
        Self { line, giving: None, pace: Pace::new(now) }
    }

    /// The next thing to send. Reads from the disk, but never with the lock.
    pub fn next<M, B>(&mut self, shared: &Shared<M, B>, now: Stamp) -> Step {
        let todo = match self.todo(shared, now) {
            Ok(todo) => todo,
            Err(step) => return step,
        };
        let record = match todo {
            Todo::Send(record) => record,
            Todo::Ask { id, name, look_at, mut offset, of } => {
                if let Some(path) = look_at {
                    offset = path.metadata().map_or(0, |left| left.len());
                }
                Record::Want { id, name, offset, of }
            }
            Todo::Open(ready) => {
                let id = ready.id;
                match open(ready) {
                    Ok((giving, offset)) => {
                        let start = Record::Start { id, offset, version: giving.version };
                        self.giving = Some(giving);
                        start
                    }
                    Err(error) => {
                        shared.with(|state| state.files.giving = None);
                        Record::Fail { id, error }
                    }
                }
            }
            Todo::Read(piece) => match self.read(piece) {
                Ok(data) => {
                    self.pace.passed(data.len());
                    return Step::Send(data);
                }
                Err(record) => {
                    self.giving = None;
                    shared.with(|state| state.files.giving = None);
                    record
                }
            },
        };
        let mut bytes = vec![SMALL];
        bytes.extend(encode(&record).unwrap_or_default());
        Step::Send(bytes)
    }

    fn todo<M, B>(&mut self, shared: &Shared<M, B>, now: Stamp) -> Result<Todo, Step> {
        let mut state = shared.lock();
        let files = &mut state.files;
        if !files.is_connected(self.line) {
            return Err(Step::Gone);
        }
        if let Some(record) = files.out.pop_front() {
            return Ok(Todo::Send(record));
        }
        let under_way = files.fetches.iter().filter(|fetching| fetching.stage != Stage::Waiting).count();
        if under_way < AHEAD
            && let Some(next) = files.fetches.iter_mut().find(|fetching| fetching.stage == Stage::Waiting)
        {
            next.stage = Stage::Asked;
            let (offset, of) = match &next.partial {
                Some(partial) => (partial.written, Some(partial.version)),
                None => (0, None),
            };
            // What an earlier run of the program has left can only be trusted if the whole can be checked.
            let look =
                next.partial.is_none() && !next.afresh && (next.fetch.sha256.is_some() || next.fetch.resume);
            let look_at = look.then(|| next.fetch.to.clone());
            return Ok(Todo::Ask { id: next.id, name: next.fetch.name.clone(), look_at, offset, of });
        }
        // The peer does not want it any more.
        if self.giving.as_ref().is_some_and(|giving| files.giving != Some(giving.id)) {
            self.giving = None;
        }
        let rate = files.rate;
        if self.giving.is_some() {
            return match self.pace.wait(rate, now) {
                Duration::ZERO => {
                    let piece = usize::try_from(rate / 10).unwrap_or(usize::MAX);
                    Ok(Todo::Read(piece.clamp(*PIECE.start(), *PIECE.end())))
                }
                wait => Err(Step::Wait(wait)),
            };
        }
        match files.ready.pop_front() {
            Some(ready) => {
                files.giving = Some(ready.id);
                Ok(Todo::Open(ready))
            }
            None => Err(Step::Wait(super::LONGEST_WAIT)),
        }
    }

    /// The next piece as a record, or how it ended.
    fn read(&mut self, piece: usize) -> Result<Vec<u8>, Record> {
        // (There is one, or nothing would be read.)
        let Some(giving) = &mut self.giving else { return Err(Record::Cancel { id: 0 }) };
        let id = giving.id;
        if giving.left == 0 {
            // Changed while it was read: what was sent may be half of the one and half of the other.
            let same = giving.path.metadata().is_ok_and(|now| Version::of(&now) == giving.version);
            return Err(match same {
                true => Record::End { id, sha256: giving.hash.finalize_reset().into() },
                false => Record::Fail { id, error: FileError::Changed },
            });
        }
        const HEAD: usize = 9;
        let length = piece.min(MAX_RECORD - HEAD).min(usize::try_from(giving.left).unwrap_or(usize::MAX));
        let mut data = vec![0; HEAD + length];
        data[0] = DATA;
        data[1..HEAD].copy_from_slice(&id.to_le_bytes());
        match giving.file.read_exact(&mut data[HEAD..]) {
            Ok(()) => {
                giving.hash.update(&data[HEAD..]);
                giving.left -= length as u64;
                Ok(data)
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                Err(Record::Fail { id, error: FileError::Changed })
            }
            Err(e) => Err(Record::Fail { id, error: unreadable(&e) }),
        }
    }
}

fn unreadable(e: &io::Error) -> FileError {
    FileError::Unreadable { error: e.to_string() }
}

/// Opens it where the peer wants to go on, or at its beginning if that was another state of it.
fn open(ready: Ready) -> Result<(Giving, u64), FileError> {
    let Ready { id, path, offset, of } = ready;
    // (Looked at first, as opening a pipe would wait for its other end.)
    if !path.metadata().map_err(|e| unreadable(&e))?.is_file() {
        return Err(FileError::NotOffered);
    }
    let mut file = File::open(&path).map_err(|e| unreadable(&e))?;
    let version = Version::of(&file.metadata().map_err(|e| unreadable(&e))?);
    let goes_on = offset <= version.size && of.is_none_or(|of| of == version);
    let offset = if goes_on { offset } else { 0 };
    file.seek(SeekFrom::Start(offset)).map_err(|e| unreadable(&e))?;
    let left = version.size - offset;
    Ok((Giving { id, file, path, version, left, hash: Sha256::new() }, offset))
}
