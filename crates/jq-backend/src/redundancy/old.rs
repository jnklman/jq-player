//! The versions of a show that gave way to the other computer's: each is kept in a file of its own, and in memory until it is
//! in one.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use jq_core::Notice;
use jq_show::ShowFile;

use crate::writer::Writer;

/// How soon what could not be written is tried again.
const AGAIN: Duration = Duration::from_secs(5);

pub struct OldVersion {
    /// Beside which file it is written, the first at which it can be.
    beside: [ShowFile; 2],
    number: u64,
    json: String,
    /// The user knows that it could not be written.
    told: bool,
}

impl OldVersion {
    pub fn new(beside: [ShowFile; 2], number: u64, json: String) -> Self {
        Self { beside, number, json, told: false }
    }

    fn write(&self) -> Result<Notice, Notice> {
        let write = |file: &ShowFile| file.keep_version(self.number, self.json.as_bytes());
        let kept = write(&self.beside[0]).or_else(|e| {
            let copy = &self.beside[1];
            std::fs::create_dir_all(copy.dir()).ok().and_then(|()| write(copy).ok()).ok_or(e)
        });
        match kept {
            Ok(path) => Ok(Notice::VersionKept {
                file: path.file_name().unwrap_or_default().to_string_lossy().into(),
                folder: path.parent().map(Into::into).unwrap_or_default(),
            }),
            Err(e) => Err(Notice::VersionNotKept { error: e.to_string().into() }),
        }
    }
}

/// Those not written yet.
pub struct OldVersions {
    failed: Vec<OldVersion>,
    at: Option<Instant>,
    back: Sender<OldVersion>,
    comes_back: Receiver<OldVersion>,
}

impl Default for OldVersions {
    fn default() -> Self {
        let (back, comes_back) = mpsc::channel();
        Self { failed: Vec::new(), at: None, back, comes_back }
    }
}

impl OldVersions {
    /// Writes it in the background.
    pub fn keep(&self, mut version: OldVersion, writer: &Writer) {
        let back = self.back.clone();
        writer.submit(None, move || {
            // (Both are told the way of the writer's failures.)
            let told = version.told;
            match version.write() {
                Ok(kept) => Err(kept),
                Err(failed) => {
                    version.told = true;
                    let _ = back.send(version);
                    if told { Ok(()) } else { Err(failed) }
                }
            }
        });
    }

    pub fn try_again(&mut self, writer: &Writer, now: Instant) {
        for version in self.comes_back.try_iter() {
            self.failed.push(version);
            self.at.get_or_insert(now + AGAIN);
        }
        if self.at.is_some_and(|at| now >= at) {
            self.at = None;
            for version in std::mem::take(&mut self.failed) {
                self.keep(version, writer);
            }
        }
    }

    pub fn waits(&self) -> bool {
        !self.failed.is_empty()
    }
}
