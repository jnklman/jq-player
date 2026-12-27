//! What is checked of files, over the simulated network.

use std::path::Path;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::*;
use crate::sim::Network;
use crate::{Config, Hello, Key, Link, Opener};

const MOMENT: Duration = Duration::from_millis(300);

struct Both {
    network: Network<String, ()>,
    giving: Link<String, ()>,
    asking: Link<String, ()>,
}

impl Both {
    fn new() -> Self {
        let network = Network::new(Instant::now(), 1);
        let key = Key::random();
        let config = |machine: &str| Config {
            version: "1".into(),
            hello: Hello { machine: machine.into(), name: machine.into(), run: "1".into(), term: 0 },
            key: Some(key.clone()),
            beat: std::sync::Arc::new(|| ()),
            wake: None,
        };
        let giving = network.machine("a").listen(([0, 0, 0, 0], 1).into(), config("a")).unwrap();
        let asking = network.machine("b").connect("a", 1, config("b")).unwrap();
        network.advance(MOMENT);
        giving.poll();
        asking.poll();
        Self { network, giving, asking }
    }

    /// Lets time pass; whatever is asked for is given from `path`. What the asking side was told but progress.
    fn pass(&self, time: Duration, path: &Path) -> Vec<Event<String>> {
        let mut told = Vec::new();
        for _ in 0..time.as_millis() / 10 {
            self.network.advance(Duration::from_millis(10));
            for event in self.giving.poll() {
                if let Event::FileWanted { id, .. } = event {
                    self.giving.serve(id, Some(path.to_owned()));
                }
            }
            told.extend(self.asking.poll());
        }
        told.retain(|event| !matches!(event, Event::FileProgress { .. }));
        told
    }

    fn fetch(&self, to: &Path, size: Option<u64>, sha256: Option<[u8; 32]>) -> FileId {
        self.asking.fetch(Fetch { name: "file".into(), to: to.to_owned(), size, sha256, resume: false })
    }
}

/// A folder, a file in it of `length` bytes, these, and their hash.
fn made(length: usize) -> (PathBuf, PathBuf, Vec<u8>, [u8; 32]) {
    let folder = jq_testdir::folder("jq-link-files");
    let bytes: Vec<u8> = (0..length).map(|i| (i / 7 % 251) as u8).collect();
    let path = folder.join("source");
    std::fs::write(&path, &bytes).unwrap();
    let hash = Sha256::digest(&bytes).into();
    (folder, path, bytes, hash)
}

#[test]
fn contents_other_than_expected_are_not_kept() {
    let both = Both::new();
    let (folder, path, ..) = made(300_000);
    let to = folder.join("part");
    let id = both.fetch(&to, None, Some([7; 32]));
    assert_eq!(both.pass(MOMENT, &path), [Event::FileFailed { id, error: FileError::Corrupt }]);
    assert!(!to.exists());
    let id = both.fetch(&to, Some(5), None);
    assert_eq!(both.pass(MOMENT, &path), [Event::FileFailed { id, error: FileError::Changed }]);
}

#[test]
fn what_an_earlier_run_has_left_is_gone_on_with_if_it_can_be_checked() {
    let both = Both::new();
    let (folder, path, bytes, hash) = made(300_000);
    let to = folder.join("part");
    let done = |id| [Event::FileDone { id, size: bytes.len() as u64, sha256: hash }];
    // The right beginning; a wrong one, which only shows at the end; something longer; and without a hash to check.
    let wrong = vec![1; 100_000];
    for (left, sha256) in [
        (&bytes[..100_000], Some(hash)),
        (&wrong, Some(hash)),
        (&vec![1; 400_000], Some(hash)),
        (&wrong, None),
    ] {
        std::fs::write(&to, left).unwrap();
        let id = both.fetch(&to, None, sha256);
        assert_eq!(both.pass(MOMENT, &path), done(id));
        assert!(std::fs::read(&to).unwrap() == bytes);
    }
}

#[test]
fn what_an_earlier_run_has_left_is_gone_on_with_if_the_owner_checks_it() {
    let both = Both::new();
    let (folder, path, bytes, _) = made(300_000);
    let to = folder.join("part");
    std::fs::write(&to, vec![1; 100_000]).unwrap();
    let (name, size) = ("file".into(), Some(300_000));
    let id = both.asking.fetch(Fetch { name, to: to.clone(), size, sha256: None, resume: true });
    let told = both.pass(MOMENT, &path);
    assert!(matches!(told[..], [Event::FileDone { id: done, size: 300_000, .. }] if done == id), "{told:?}");
    let come = std::fs::read(&to).unwrap();
    assert!(come[..100_000] == vec![1; 100_000] && come[100_000..] == bytes[100_000..]);
}

#[test]
fn a_file_changed_between_two_connections_begins_anew() {
    let both = Both::new();
    let (folder, path, ..) = made(1 << 20);
    let to = folder.join("part");
    both.giving.set_file_rate(1 << 20);
    let id = both.fetch(&to, None, None);
    both.pass(MOMENT, &path);
    let come = to.metadata().unwrap().len();
    assert!(come > 100_000 && come < 1 << 20, "{come}");
    both.network.cut();
    let changed = vec![9; (1 << 20) + 1];
    std::fs::write(&path, &changed).unwrap();
    both.network.rejoin();
    both.giving.set_file_rate(UNLIMITED);
    let told = both.pass(2 * MOMENT, &path);
    let sha256 = Sha256::digest(&changed).into();
    assert_eq!(told.last(), Some(&Event::FileDone { id, size: changed.len() as u64, sha256 }));
    assert!(std::fs::read(&to).unwrap() == changed);
}

#[test]
fn a_file_changed_while_it_is_read_is_not_taken() {
    let both = Both::new();
    let (folder, path, ..) = made(1 << 20);
    both.giving.set_file_rate(1 << 20);
    let id = both.fetch(&folder.join("part"), None, None);
    both.pass(MOMENT, &path);
    std::fs::write(&path, vec![9; 1 << 20]).unwrap();
    both.giving.set_file_rate(UNLIMITED);
    assert_eq!(both.pass(MOMENT, &path), [Event::FileFailed { id, error: FileError::Changed }]);
}

#[test]
fn a_cancelled_file_makes_way_for_the_next() {
    let both = Both::new();
    let (folder, path, bytes, sha256) = made(1 << 20);
    both.giving.set_file_rate(100_000);
    let first = both.fetch(&folder.join("first"), None, None);
    let second = both.fetch(&folder.join("second"), None, None);
    both.pass(MOMENT, &path);
    both.asking.cancel(first);
    both.giving.set_file_rate(UNLIMITED);
    let size = bytes.len() as u64;
    assert_eq!(both.pass(MOMENT, &path), [Event::FileDone { id: second, size, sha256 }]);
}

#[test]
fn many_small_and_empty_files_come_in_order() {
    let both = Both::new();
    let (folder, path, ..) = made(0);
    let asked: Vec<FileId> =
        (0..50).map(|i| both.fetch(&folder.join(i.to_string()), Some(0), None)).collect();
    let came: Vec<FileId> = both
        .pass(Duration::from_secs(3), &path)
        .into_iter()
        .map(|event| match event {
            Event::FileDone { id, size: 0, .. } => id,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(came, asked);
}

#[test]
fn a_peer_that_asks_for_too_much_or_talks_nonsense_loses_the_connection_for_files() {
    let both = Both::new();
    let shared = both.giving.shared();
    let now = shared.time.now();
    let line = shared.with(|state| state.files.connected(Box::new(|| {})));
    let mut taker = Taker::new(line, now);
    let mut take = |record: &Record| {
        let bytes = [&[SMALL], &crate::record::encode(record).unwrap()[..]].concat();
        taker.take(shared, &bytes, now).is_ok()
    };
    let want = |id, name: String| Record::Want { id, name, offset: 0, of: None };
    assert!(!take(&want(1, "x".repeat(crate::MAX_FILE_NAME + 1))));
    let version = Version { size: 5, changed: 0 };
    assert!(!take(&Record::Start { id: 1, offset: 6, version }));
    // Nobody has asked for it here: there is nowhere it could be written to.
    assert!(take(&Record::Start { id: 1, offset: 0, version }));
    assert!((0..100).position(|id| !take(&want(id, "file".into()))) == Some(MAX_WANTED));
    let mut random = fastrand::Rng::with_seed(2);
    for _ in 0..20_000 {
        let bytes: Vec<u8> = (0..random.usize(0..30)).map(|_| random.u8(..)).collect();
        let _ = taker.take(shared, &bytes, now);
    }
}

#[test]
fn a_rate_is_kept_and_a_change_counts_at_once() {
    let mut pace = Pace::new(Stamp(0));
    assert_eq!(pace.wait(1000, Stamp(0)), Duration::ZERO);
    pace.passed(100);
    assert_eq!(pace.wait(1000, Stamp(0)), Duration::from_millis(100));
    assert_eq!(pace.wait(1000, Stamp(50_000)), Duration::from_millis(50));
    assert_eq!(pace.wait(0, Stamp(60_000)), LONGEST_WAIT);
    assert_eq!(pace.wait(UNLIMITED, Stamp(60_000)), Duration::ZERO);
    assert_eq!(pace.wait(1000, Stamp(60_000)), Duration::ZERO);
}
