//! The receiving side of the connection for files: writes what comes, checks it, and takes the peer's wishes.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{DATA, MAX_ERROR, MAX_WANTED, Pace, Partial, Record, SMALL, Stage, Version, Wanted};
use crate::clock::Stamp;
use crate::error::FileError;
use crate::record::decode;
use crate::shared::Shared;
use crate::{Event, FileId, MAX_FILE_NAME, WantedId};

const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// What came in makes no sense.
#[derive(Debug)]
pub(crate) struct Broken;

/// The file being written.
struct Taking {
    id: u64,
    partial: Partial,
    /// Of what has come on this connection, if that is not all.
    since: Option<Sha256>,
    to: PathBuf,
    expected: Option<[u8; 32]>,
    told: Stamp,
}

pub(crate) struct Taker {
    line: u64,
    taking: Option<Taking>,
    pace: Pace,
}

impl Taker {
    pub fn new(line: u64, now: Stamp) -> Self {
        Self { line, taking: None, pace: Pace::new(now) }
    }

    /// How long to wait before the next record is taken: the peer then waits as well.
    pub fn delay(&mut self, rate: u64, now: Stamp) -> Duration {
        self.pace.wait(rate, now)
    }

    /// Takes a record. Writes to the disk, but never with the lock.
    pub fn take<M, B>(&mut self, shared: &Shared<M, B>, record: &[u8], now: Stamp) -> Result<(), Broken> {
        let (&kind, contents) = record.split_first().ok_or(Broken)?;
        match kind {
            DATA => {
                let (id, data) = contents.split_first_chunk().ok_or(Broken)?;
                self.pace.passed(data.len());
                self.data(shared, u64::from_le_bytes(*id), data, now);
                Ok(())
            }
            SMALL => match decode(contents).ok_or(Broken)? {
                Record::Want { id, name, offset, of } => self.want(shared, id, name, offset, of),
                Record::Cancel { id } => {
                    self.cancel(shared, id);
                    Ok(())
                }
                Record::Start { id, offset, version } => self.start(shared, id, offset, version, now),
                Record::End { id, sha256 } => {
                    self.end(shared, id, sha256);
                    Ok(())
                }
                Record::Fail { id, error } => {
                    self.fail(shared, id, error);
                    Ok(())
                }
            },
            _ => Err(Broken),
        }
    }

    /// The connection is gone: what has come so far is kept for the next.
    pub fn leave<M, B>(&mut self, shared: &Shared<M, B>) {
        let Some(Taking { id, partial, .. }) = self.taking.take() else { return };
        shared.with(|state| {
            if let Some(fetching) = state.files.fetching(id) {
                fetching.partial = Some(partial);
                fetching.stage = Stage::Waiting;
            }
        });
    }

    fn want<M, B>(
        &self,
        shared: &Shared<M, B>,
        id: u64,
        name: String,
        offset: u64,
        of: Option<Version>,
    ) -> Result<(), Broken> {
        shared.with(|state| {
            let files = &mut state.files;
            if !files.is_connected(self.line) {
                return Ok(());
            }
            let known = files.wanted.iter().any(|wanted| wanted.id == id)
                || files.ready.iter().any(|ready| ready.id == id)
                || files.giving == Some(id);
            if known || name.len() > MAX_FILE_NAME || files.wanted.len() + files.ready.len() >= MAX_WANTED {
                return Err(Broken);
            }
            let wanted = WantedId(files.new_id());
            files.wanted.push(Wanted { wanted, id, offset, of });
            state.tell(Event::FileWanted { id: wanted, name });
            Ok(())
        })
    }

    fn cancel<M, B>(&self, shared: &Shared<M, B>, id: u64) {
        shared.with(|state| {
            let files = &mut state.files;
            files.ready.retain(|ready| ready.id != id);
            files.giving = files.giving.filter(|giving| *giving != id);
            if let Some(place) = files.wanted.iter().position(|wanted| wanted.id == id) {
                let gone = files.wanted.remove(place).wanted;
                state.untell(|event| matches!(event, Event::FileWanted { id, .. } if *id == gone));
            }
        });
    }

    fn start<M, B>(
        &mut self,
        shared: &Shared<M, B>,
        id: u64,
        offset: u64,
        version: Version,
        now: Stamp,
    ) -> Result<(), Broken> {
        // (One that was cancelled has no end.)
        self.taking.take_if(|taking| shared.lock().files.fetching(taking.id).is_none());
        if self.taking.is_some() || offset > version.size {
            return Err(Broken);
        }
        let found = shared.with(|state| {
            let files = &mut state.files;
            let Some(fetching) = files.fetching(id).filter(|fetching| fetching.stage == Stage::Asked) else {
                // Cancelled just as it was asked for.
                files.out.push_back(Record::Cancel { id });
                return None;
            };
            if fetching.fetch.size.is_some_and(|size| size != version.size) {
                files.out.push_back(Record::Cancel { id });
                state.fetch_failed(id, FileError::Changed);
                return None;
            }
            fetching.stage = Stage::Arriving;
            Some((fetching.partial.take(), fetching.fetch.clone()))
        });
        let Some((partial, fetch)) = found else { return Ok(()) };
        let partial = match partial {
            Some(partial) if offset > 0 && partial.written == offset && partial.version == version => {
                Ok(partial)
            }
            _ => begin(&fetch.to, offset, version),
        };
        match partial {
            Ok(partial) => {
                let since = (offset > 0).then(Sha256::new);
                // (The first progress is told at once.)
                let told = Stamp(i64::MIN);
                self.taking = Some(Taking { id, partial, since, to: fetch.to, expected: fetch.sha256, told });
                self.progress(shared, now);
            }
            Err(e) => self.unwritable(shared, id, &e),
        }
        Ok(())
    }

    fn data<M, B>(&mut self, shared: &Shared<M, B>, id: u64, data: &[u8], now: Stamp) {
        // Of one that was cancelled or has failed, pieces may still be on their way.
        let Some(taking) = self.taking.as_mut().filter(|taking| taking.id == id) else { return };
        if shared.lock().files.fetching(id).is_none() {
            self.taking = None;
            return;
        }
        let partial = &mut taking.partial;
        if partial.written + data.len() as u64 > partial.version.size {
            self.give_up(shared, id, FileError::Changed);
            return;
        }
        if let Err(e) = partial.file.write_all(data) {
            self.unwritable(shared, id, &e);
            return;
        }
        partial.hash.update(data);
        partial.written += data.len() as u64;
        if let Some(since) = &mut taking.since {
            since.update(data);
        }
        if now.since(taking.told) >= PROGRESS_EVERY {
            self.progress(shared, now);
        }
    }

    fn progress<M, B>(&mut self, shared: &Shared<M, B>, now: Stamp) {
        let Some(taking) = &mut self.taking else { return };
        taking.told = now;
        let (id, bytes, size) = (FileId(taking.id), taking.partial.written, taking.partial.version.size);
        shared.with(|state| {
            state.untell(|event| matches!(event, Event::FileProgress { id: of, .. } if *of == id));
            if state.files.fetching(id.0).is_some() {
                state.tell(Event::FileProgress { id, bytes, size });
            }
        });
    }

    fn end<M, B>(&mut self, shared: &Shared<M, B>, id: u64, sent: [u8; 32]) {
        let Some(taking) = self.taking.take_if(|taking| taking.id == id) else { return };
        let Taking { partial: Partial { file, written, hash, version }, since, to, expected, .. } = taking;
        let went_on = since.is_some();
        let sha256: [u8; 32] = hash.finalize().into();
        let came: [u8; 32] = since.map_or(sha256, |since| since.finalize().into());
        let right =
            written == version.size && came == sent && expected.is_none_or(|expected| expected == sha256);
        if !right {
            drop(file);
            // What was there before may have been something else.
            let again = went_on
                && shared.with(|state| {
                    let fetching = state.files.fetching(id).filter(|fetching| !fetching.afresh);
                    let Some(fetching) = fetching else { return false };
                    fetching.afresh = true;
                    fetching.stage = Stage::Waiting;
                    true
                });
            if !again {
                let _ = std::fs::remove_file(&to);
                shared.with(|state| {
                    if state.files.fetching(id).is_some() {
                        state.fetch_failed(id, FileError::Corrupt);
                    }
                });
            }
            return;
        }
        if let Err(e) = file.sync_all() {
            self.unwritable(shared, id, &e);
            return;
        }
        // Closed before its owner moves it.
        drop(file);
        shared.with(|state| {
            state.untell(|event| matches!(event, Event::FileProgress { id: of, .. } if of.0 == id));
            if state.files.fetching(id).is_some() {
                state.files.fetches.retain(|fetching| fetching.id != id);
                state.tell(Event::FileDone { id: FileId(id), size: version.size, sha256 });
            }
        });
    }

    /// The peer cannot give it.
    fn fail<M, B>(&mut self, shared: &Shared<M, B>, id: u64, error: FileError) {
        self.taking.take_if(|taking| taking.id == id);
        let error = match error {
            FileError::Unreadable { error } | FileError::Unwritable { error } => {
                FileError::Unreadable { error: error.chars().take(MAX_ERROR).collect() }
            }
            other => other,
        };
        shared.with(|state| {
            if state.files.fetching(id).is_some_and(|fetching| fetching.stage != Stage::Waiting) {
                state.fetch_failed(id, error);
            }
        });
    }

    fn unwritable<M, B>(&mut self, shared: &Shared<M, B>, id: u64, e: &io::Error) {
        self.give_up(shared, id, FileError::Unwritable { error: e.to_string() });
    }

    fn give_up<M, B>(&mut self, shared: &Shared<M, B>, id: u64, error: FileError) {
        self.taking = None;
        shared.with(|state| {
            if state.files.fetching(id).is_some() {
                state.files.out.push_back(Record::Cancel { id });
                state.fetch_failed(id, error);
            }
        });
    }
}

/// Opens the file to write from `offset` on, reading what is before it for the hash.
fn begin(to: &Path, offset: u64, version: Version) -> io::Result<Partial> {
    let mut hash = Sha256::new();
    if offset == 0 {
        return Ok(Partial { file: File::create(to)?, written: 0, hash, version });
    }
    let mut file = OpenOptions::new().read(true).write(true).open(to)?;
    let mut left = offset;
    let mut buffer = vec![0; 1 << 20];
    while left > 0 {
        let length = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        file.read_exact(&mut buffer[..length])?;
        hash.update(&buffer[..length]);
        left -= length as u64;
    }
    file.set_len(offset)?;
    file.seek(SeekFrom::Start(offset))?;
    Ok(Partial { file, written: offset, hash, version })
}
