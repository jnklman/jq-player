//! The hashes of media files, by which the two computers tell whether they have the same: known ones are kept across
//! starts of the program and taken from the peak cache, others are read, slowly while cues run.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jq_core::PeakCache;
use jq_core::peaks::hash_file;
use jq_i18n::Detail;
use jq_media::MediaError;
use jq_show::files;
use jq_show::paths::{self, FileStamp};
use serde::{Deserialize, Serialize};

/// Above this those of files that are gone are forgotten.
const MOST: usize = 20_000;
/// The longest nap of [`Pace::spend`], so that it ends in time.
const NAP: Duration = Duration::from_millis(100);

/// What a file holds, whatever it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ContentHash(u64, u64);

impl From<u128> for ContentHash {
    fn from(hash: u128) -> Self {
        Self((hash >> 64) as u64, hash as u64)
    }
}

impl std::fmt::Display for ContentHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}{:016x}", self.0, self.1)
    }
}

/// How fast files are read in the background, in bytes per second, and whether at all.
#[derive(Clone)]
pub struct Pace {
    rate: Arc<AtomicU64>,
    over: Arc<AtomicBool>,
}

impl Pace {
    pub fn new(rate: u64) -> Self {
        Self { rate: Arc::new(AtomicU64::new(rate)), over: Arc::default() }
    }

    /// The same rate for another task, which ends by itself.
    pub fn task(&self) -> Self {
        Self { rate: self.rate.clone(), over: Arc::default() }
    }

    pub fn set(&self, rate: u64) {
        self.rate.store(rate, Ordering::Relaxed);
    }

    pub fn end(&self) {
        self.over.store(true, Ordering::Relaxed);
    }

    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// Takes the time that `bytes` may take; false: it is over.
    pub fn spend(&self, bytes: usize) -> bool {
        let mut left = bytes as f64;
        while left > 0.0 && !self.is_over() {
            let rate = self.rate.load(Ordering::Relaxed);
            if rate == jq_link::UNLIMITED {
                break;
            }
            let nap = Duration::from_secs_f64((left / rate.max(1) as f64).min(NAP.as_secs_f64()));
            std::thread::sleep(nap);
            left -= (nap.as_secs_f64() * rate as f64).max(1.0);
        }
        !self.is_over()
    }
}

/// Why a file has no hash.
#[derive(Clone, Debug, PartialEq)]
pub enum NoHash {
    Gone,
    Unreadable(Detail),
    /// Written to while it was read.
    Changed,
    /// It was to end.
    Ended,
}

/// By path, with the stamp the file had.
type Known = BTreeMap<PathBuf, (String, ContentHash)>;

pub struct Hashes {
    file: PathBuf,
    peaks: Arc<PeakCache>,
    /// Read from the file when they are first needed; whether there are new ones.
    known: Mutex<Option<(Known, bool)>>,
}

impl Hashes {
    /// Kept in `file`.
    pub fn new(file: PathBuf, peaks: Arc<PeakCache>) -> Self {
        Self { file, peaks, known: Mutex::default() }
    }

    fn with<R>(&self, work: impl FnOnce(&mut Known, &mut bool) -> R) -> R {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let (known, new) = known.get_or_insert_with(|| (files::read_json(&self.file), false));
        work(known, new)
    }

    /// The hash of `path` as it is now, if that needs no reading.
    pub fn known(&self, path: &Path, stamp: &FileStamp) -> Option<ContentHash> {
        let of = as_text(stamp);
        let known =
            self.with(|known, _| known.get(path).filter(|(stamp, _)| *stamp == of).map(|(_, hash)| *hash));
        known.or_else(|| self.peaks.known_hash(path, stamp).map(ContentHash::from))
    }

    /// The hash of `path`, read if it has to be; `read` is told of each piece and ends it with `false`.
    pub fn of(&self, path: &Path, read: &dyn Fn(usize) -> bool) -> Result<(FileStamp, ContentHash), NoHash> {
        let before = paths::stamp(path).ok_or(NoHash::Gone)?;
        if let Some(hash) = self.known(path, &before) {
            return Ok((before, hash));
        }
        let hash = hash_file(path, read).map_err(|e| match e {
            MediaError::Cancelled => NoHash::Ended,
            e => NoHash::Unreadable(e.detail()),
        })?;
        if paths::stamp(path) != Some(before) {
            return Err(NoHash::Changed);
        }
        self.note(path, &before, hash.into());
        Ok((before, hash.into()))
    }

    pub fn note(&self, path: &Path, stamp: &FileStamp, hash: ContentHash) {
        self.with(|known, new| {
            known.insert(path.to_owned(), (as_text(stamp), hash));
            *new = true;
        });
    }

    /// Writes them down if there are new ones. Not on the show thread.
    pub fn save(&self) {
        let known = self.with(|known, new| std::mem::take(new).then(|| known.clone()));
        let Some(mut known) = known else { return };
        if known.len() > MOST {
            known.retain(|path, _| path.exists());
            self.with(|all, _| all.clone_from(&known));
        }
        let folder = self.file.parent().map_or(Ok(()), std::fs::create_dir_all);
        let json = serde_json::to_vec(&known).unwrap_or_default();
        // Without them the files are only read again.
        if let Err(e) = folder.and_then(|()| files::write_cached(&self.file, &json)) {
            eprintln!("{}: {e}", self.file.display());
        }
    }
}

fn as_text(stamp: &FileStamp) -> String {
    let modified = stamp.modified.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let (device, node, changed, nanos) = stamp.id;
    format!("{} {} {device} {node} {changed} {nanos}", stamp.len, modified.unwrap_or_default().as_nanos())
}

/// Copies `from` to `to` and checks that it is what it should be; what was at `to` is overwritten.
pub fn copy_checked(
    hashes: &Hashes,
    from: &Path,
    to: &Path,
    hash: ContentHash,
    pace: &Pace,
) -> Result<bool, paths::CopyError> {
    if let Err(e) = std::fs::remove_file(to)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    let before = Cell::new(0);
    paths::copy_file(from, to, |done| pace.spend((done - before.replace(done)) as usize))?;
    Ok(hashes.of(to, &|bytes| pace.spend(bytes)).is_ok_and(|(_, came)| came == hash))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::testing::tempdir;

    #[test]
    fn a_hash_is_kept_until_the_file_changes() {
        let dir = tempdir("media-hashes");
        let path = dir.join("a.wav");
        std::fs::write(&path, b"one").unwrap();
        let open = || Hashes::new(dir.join("hashes.json"), Arc::new(PeakCache::disabled()));
        let hashes = open();
        let never = |_: usize| -> bool { panic!("read") };
        let (stamp, one) = hashes.of(&path, &|_| true).unwrap();
        assert_eq!(hashes.of(&path, &never), Ok((stamp, one)));
        hashes.save();
        assert_eq!(open().of(&path, &never), Ok((stamp, one)));

        // Other contents of the same size.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&path, b"two").unwrap();
        assert_ne!(open().of(&path, &|_| true).unwrap().1, one);
        assert_eq!(open().of(&path, &|_| false), Err(NoHash::Ended));
        let writes = |_: usize| std::fs::write(&path, b"three").is_ok();
        assert_eq!(open().of(&path, &writes), Err(NoHash::Changed));
        assert_eq!(open().of(&dir, &|_| true), Err(NoHash::Gone));
    }

    #[test]
    fn the_peak_cache_is_asked_first() {
        let dir = tempdir("media-hashes-peaks");
        let path = dir.join("a.wav");
        let mut wav = crate::remote::render::wav_header(100).to_vec();
        wav.resize(wav.len() + 400, 0);
        std::fs::write(&path, wav).unwrap();
        let peaks = Arc::new(PeakCache::new(dir.join("peaks")));
        peaks.peaks(&path, &|| true).unwrap();
        let hashes = Hashes::new(dir.join("hashes.json"), peaks);
        let (stamp, hash) = hashes.of(&path, &|_| panic!("read")).unwrap();
        let alone = Hashes::new(dir.join("other.json"), Arc::new(PeakCache::disabled()));
        assert_eq!(alone.of(&path, &|_| true), Ok((stamp, hash)));
    }

    #[test]
    fn a_pace_is_kept_and_ends() {
        let pace = Pace::new(1_000_000);
        let start = Instant::now();
        assert!(pace.spend(100_000));
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(95), "{took:?}");
        pace.set(jq_link::UNLIMITED);
        assert!(pace.spend(usize::MAX));
        pace.set(1);
        pace.end();
        assert!(!pace.spend(100_000));
        assert!(pace.task().spend(0));
    }
}
