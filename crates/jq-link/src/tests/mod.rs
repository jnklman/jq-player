mod hostile;
mod net;
mod simulated;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::{Config, Event, Fetch, FileId, Hello, Key, Link};

type TestLink = Link<String, u32>;
type TestEvent = Event<String>;

const HOME: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

fn config(machine: &str, key: Option<&Key>) -> Config<u32> {
    let hello =
        Hello { machine: machine.into(), name: format!("Machine {machine}"), run: "1".into(), term: 3 };
    Config { version: "1.2.3".into(), hello, key: key.cloned(), beat: std::sync::Arc::new(|| 0), wake: None }
}

/// A listening link and one that connects to it, paired already.
fn pair_of_links() -> (TestLink, TestLink) {
    let key = Key::random();
    let primary = Link::listen(HOME, config("a", Some(&key))).unwrap();
    let backup = Link::connect("127.0.0.1", primary.port().unwrap(), config("b", Some(&key))).unwrap();
    connected(&primary);
    connected(&backup);
    (primary, backup)
}

/// Polls until an event is what is looked for; others are passed over.
fn until<T>(link: &TestLink, mut wanted: impl FnMut(TestEvent) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut others = Vec::new();
    while Instant::now() < deadline {
        // (What comes after it in the same poll is lost to the test.)
        for event in link.poll() {
            let text = format!("{event:?}");
            if let Some(found) = wanted(event) {
                return found;
            }
            others.push(text);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("only {others:?}");
}

fn connected(link: &TestLink) -> crate::Peer {
    until(link, |event| match event {
        Event::Connected(peer) => Some(peer),
        _ => None,
    })
}

fn lost(link: &TestLink) -> crate::Lost {
    until(link, |event| match event {
        Event::Lost(why) => Some(why),
        _ => None,
    })
}

fn message(link: &TestLink) -> String {
    until(link, |event| match event {
        Event::Message(message) => Some(message),
        _ => None,
    })
}

/// A file of random bytes, and its hash.
fn file(name: &str, length: usize) -> (PathBuf, Vec<u8>, [u8; 32]) {
    let path = jq_testdir::folder("jq-link").join(name);
    let mut bytes = vec![0; length];
    fastrand::Rng::with_seed(length as u64).fill(&mut bytes);
    std::fs::write(&path, &bytes).unwrap();
    let hash = Sha256::digest(&bytes).into();
    (path, bytes, hash)
}

fn fetch(link: &TestLink, name: &str, to: &std::path::Path, sha256: Option<[u8; 32]>) -> FileId {
    link.fetch(Fetch { name: name.into(), to: to.to_owned(), size: None, sha256, resume: false })
}
