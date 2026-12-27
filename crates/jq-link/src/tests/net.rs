//! Over real TCP on this machine.

use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::discovery::Search;
use crate::error::{Lost, PairingError, Refusal};
use crate::{FileError, UNLIMITED};

fn pairing(link: &TestLink) -> Result<Key, PairingError> {
    until(link, |event| match event {
        Event::Paired { key, .. } => Some(Ok(key)),
        Event::PairingFailed(error) => Some(Err(error)),
        _ => None,
    })
}

fn refused(link: &TestLink) -> Refusal {
    until(link, |event| match event {
        Event::Refused { why, .. } => Some(why),
        _ => None,
    })
}

#[test]
fn the_right_code_pairs_and_connects() {
    let primary: TestLink = Link::listen(HOME, config("a", None)).unwrap();
    let backup: TestLink = Link::connect("127.0.0.1", primary.port().unwrap(), config("b", None)).unwrap();
    let code = primary.start_pairing();
    assert_eq!(code.len(), 6);
    // As it may be typed.
    backup.pair(&format!(" {} {}", &code[..3], &code[3..]));
    let key = pairing(&backup).unwrap();
    assert_eq!(pairing(&primary).unwrap(), key);
    assert!(!primary.is_pairing(), "a code is good once");
    assert_eq!(connected(&backup).hello.name, "Machine a");
    let peer = connected(&primary);
    assert_eq!((peer.hello.machine.as_str(), peer.hello.term, peer.address.as_str()), ("b", 3, "127.0.0.1"));
}

#[test]
fn a_few_wrong_codes_void_the_right_one() {
    let primary: TestLink = Link::listen(HOME, config("a", None)).unwrap();
    let backup: TestLink = Link::connect("127.0.0.1", primary.port().unwrap(), config("b", None)).unwrap();
    backup.pair("123456");
    assert_eq!(pairing(&backup), Err(PairingError::NotOpen));
    let code = primary.start_pairing();
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for left in [2, 1, 0] {
        backup.pair(wrong);
        assert_eq!(pairing(&backup), Err(PairingError::WrongCode { left }));
        assert_eq!(pairing(&primary), Err(PairingError::WrongCode { left }));
    }
    backup.pair(&code);
    assert_eq!(pairing(&backup), Err(PairingError::NotOpen));
    assert_eq!(primary.peer(), None);
}

#[test]
fn another_key_or_none_is_refused_on_both_sides() {
    let primary: TestLink = Link::listen(HOME, config("a", Some(&Key::random()))).unwrap();
    let port = primary.port().unwrap();
    let backup: TestLink = Link::connect("127.0.0.1", port, config("b", Some(&Key::random()))).unwrap();
    assert_eq!(refused(&backup), Refusal::WrongKey);
    assert_eq!(refused(&primary), Refusal::WrongKey);
    primary.set_key(None);
    backup.set_key(Some(Key::random()));
    assert_eq!(refused(&backup), Refusal::NotPaired);
}

#[test]
fn another_version_is_refused_before_anything_else() {
    let key = Key::random();
    let primary: TestLink = Link::listen(HOME, config("a", Some(&key))).unwrap();
    let port = primary.port().unwrap();
    let older = Config { version: "1.2.2".into(), ..config("b", Some(&key)) };
    let backup: TestLink = Link::connect("127.0.0.1", port, older).unwrap();
    assert_eq!(refused(&backup), Refusal::Version { theirs: "1.2.3".into() });
    assert_eq!(refused(&primary), Refusal::Version { theirs: "1.2.2".into() });
    primary.start_pairing();
    backup.pair("123456");
    let why = Refusal::Version { theirs: "1.2.3".into() };
    assert_eq!(pairing(&backup), Err(PairingError::Refused { why }));
    assert!(primary.is_pairing());
}

#[test]
fn there_is_one_peer_and_no_machine_is_its_own() {
    let key = Key::random();
    let primary: TestLink = Link::listen(HOME, config("a", Some(&key))).unwrap();
    let port = primary.port().unwrap();
    let copied: TestLink = Link::connect("127.0.0.1", port, config("a", Some(&key))).unwrap();
    assert_eq!(refused(&copied), Refusal::SameMachine);
    let first: TestLink = Link::connect("127.0.0.1", port, config("b", Some(&key))).unwrap();
    connected(&first);
    let second: TestLink = Link::connect("127.0.0.1", port, config("c", Some(&key))).unwrap();
    assert_eq!(refused(&second), Refusal::Busy);
    // The same machine takes its own place.
    connected(&primary);
    let again: TestLink = Link::connect("127.0.0.1", port, config("b", Some(&key))).unwrap();
    connected(&again);
    assert_eq!(lost(&primary), Lost::Replaced);
}

#[test]
fn messages_come_in_order_both_ways_and_long_ones_whole() {
    let (primary, backup) = pair_of_links();
    let long = "loud ".repeat(1_000_000);
    assert!(primary.send("first".into()) && primary.send(long.clone()) && primary.send("last".into()));
    assert!(backup.send("back".into()));
    let mut came = Vec::new();
    until(&backup, |event| {
        if let Event::Message(message) = event {
            came.push(message);
        }
        (came.len() == 3).then_some(())
    });
    assert!(came == ["first".to_owned(), long, "last".to_owned()]);
    assert_eq!(message(&primary), "back");
}

#[test]
fn whoever_is_told_is_woken() {
    let key = Key::random();
    let (tell, told) = std::sync::mpsc::channel();
    let wake: crate::Wake = std::sync::Arc::new(move || {
        let _ = tell.send(());
    });
    let primary: TestLink =
        Link::listen(HOME, Config { wake: Some(wake), ..config("a", Some(&key)) }).unwrap();
    let _backup: TestLink =
        Link::connect("127.0.0.1", primary.port().unwrap(), config("b", Some(&key))).unwrap();
    told.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(matches!(primary.poll()[..], [Event::Connected(_)]));
}

#[test]
fn a_closed_link_says_goodbye_and_is_connected_to_again() {
    let (primary, backup) = pair_of_links();
    let port = primary.port().unwrap();
    let key = primary.shared_key();
    primary.send("last words".into());
    primary.finish(Duration::from_secs(5));
    assert_eq!(message_then_lost(&backup), ("last words".to_owned(), Lost::Left));
    // At once on the same port, as after a change of the settings.
    let primary: TestLink =
        Link::listen((Ipv4Addr::LOCALHOST, port).into(), config("a", key.as_ref())).unwrap();
    connected(&primary);
    connected(&backup);
}

fn message_then_lost(link: &TestLink) -> (String, Lost) {
    let mut last = String::new();
    until(link, |event| match event {
        Event::Message(message) => {
            last = message;
            None
        }
        Event::Lost(why) => Some((std::mem::take(&mut last), why)),
        _ => None,
    })
}

#[test]
fn nobody_there_is_told_once_and_dropping_takes_no_time() {
    let gone = TcpListener::bind(HOME).unwrap().local_addr().unwrap().port();
    let backup: TestLink = Link::connect("127.0.0.1", gone, config("b", Some(&Key::random()))).unwrap();
    until(&backup, |event| matches!(event, Event::Unreachable(_)).then_some(()));
    std::thread::sleep(Duration::from_millis(1200));
    assert!(backup.poll().is_empty());
    // A name nobody has, and an address that never answers.
    for host in ["no-such-host.invalid", "192.0.2.1"] {
        let link: TestLink = Link::connect(host, gone, config("b", Some(&Key::random()))).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let before = Instant::now();
        drop(link);
        assert!(before.elapsed() < Duration::from_millis(100));
    }
}

#[test]
fn heartbeats_go_on_while_the_owner_stands_still() {
    let key = Key::random();
    let value = Arc::new(AtomicU32::new(0));
    let told = value.clone();
    let beat = Arc::new(move || told.load(Ordering::Relaxed));
    let primary = Link::listen(HOME, Config { beat, ..config("a", Some(&key)) }).unwrap();
    let backup: TestLink =
        Link::connect("127.0.0.1", primary.port().unwrap(), config("b", Some(&key))).unwrap();
    connected(&primary);
    connected(&backup);
    value.store(7, Ordering::Relaxed);
    let started = Instant::now();
    let mut idle = Duration::ZERO;
    while idle < Duration::from_millis(1500) {
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(!backup.poll().iter().any(|event| matches!(event, Event::Lost(_))));
        std::thread::sleep(Duration::from_millis(20));
        if let Some(beat) = backup.peer_beat() {
            idle = beat.idle;
        }
    }
    assert_eq!(backup.peer_beat().unwrap().value, 7);
    primary.poll();
    std::thread::sleep(Duration::from_millis(300));
    assert!(backup.peer_beat().unwrap().idle < Duration::from_millis(1500));
    // Two clocks of the same machine.
    let now = Instant::now();
    let there = backup.instant(primary.stamp(now)).unwrap();
    let apart = there.max(now) - there.min(now);
    assert!(apart < Duration::from_millis(20), "{apart:?}, {:?}", backup.clock());
}

#[test]
fn a_large_file_comes_whole_while_messages_pass() {
    let (primary, backup) = pair_of_links();
    let (path, bytes, hash) = file("large.wav", 48 << 20);
    let to = path.with_file_name("large.part");
    let id = fetch(&backup, "large.wav", &to, None);
    serve_one(&primary, "large.wav", Some(path));
    assert!(primary.send("go".into()));
    let (mut progress, mut gone) = (0, false);
    until(&backup, |event| match event {
        Event::Message(message) => {
            gone = message == "go";
            None
        }
        Event::FileProgress { id: of, bytes: come, size } => {
            assert!(of == id && come >= progress && size == bytes.len() as u64);
            progress = come;
            None
        }
        Event::FileDone { id: of, size, sha256 } => {
            assert_eq!((of, size, sha256), (id, bytes.len() as u64, hash));
            Some(())
        }
        _ => None,
    });
    assert!(gone || message(&backup) == "go");
    assert!(std::fs::read(&to).unwrap() == bytes);
}

fn serve_one(link: &TestLink, wanted: &str, path: Option<PathBuf>) {
    until(link, |event| match event {
        Event::FileWanted { id, name } => {
            assert_eq!(name, wanted);
            link.serve(id, path.clone());
            Some(())
        }
        _ => None,
    });
}

fn done(link: &TestLink) -> Result<FileId, FileError> {
    until(link, |event| match event {
        Event::FileDone { id, .. } => Some(Ok(id)),
        Event::FileFailed { error, .. } => Some(Err(error)),
        _ => None,
    })
}

#[test]
fn a_halted_file_goes_on_at_once_and_holds_up_nobody() {
    let (primary, backup) = pair_of_links();
    let (path, bytes, _) = file("slow.wav", 4 << 20);
    let to = path.with_file_name("slow.part");
    primary.set_file_rate(0);
    fetch(&backup, "slow.wav", &to, None);
    serve_one(&primary, "slow.wav", Some(path));
    std::thread::sleep(Duration::from_millis(400));
    assert!(to.metadata().map_or(0, |now| now.len()) < 64 << 10);
    primary.send("go".into());
    let before = Instant::now();
    assert_eq!(message(&backup), "go");
    assert!(before.elapsed() < Duration::from_millis(300));
    primary.set_file_rate(UNLIMITED);
    done(&backup).unwrap();
    assert!(std::fs::read(&to).unwrap() == bytes);
}

#[test]
fn a_cut_file_goes_on_where_it_was() {
    let (primary, backup) = pair_of_links();
    let key = primary.shared_key();
    let port = primary.port().unwrap();
    let (path, bytes, hash) = file("cut.wav", 16 << 20);
    let to = path.with_file_name("cut.part");
    primary.set_file_rate(20 << 20);
    fetch(&backup, "cut.wav", &to, Some(hash));
    serve_one(&primary, "cut.wav", Some(path.clone()));
    until(&backup, |event| match event {
        Event::FileProgress { bytes, .. } if bytes > 2 << 20 => Some(()),
        _ => None,
    });
    drop(primary);
    assert_eq!(lost(&backup), Lost::Left);
    let primary: TestLink =
        Link::listen((Ipv4Addr::LOCALHOST, port).into(), config("a", key.as_ref())).unwrap();
    serve_one(&primary, "cut.wav", Some(path));
    let first = until(&backup, |event| match event {
        Event::FileProgress { bytes, .. } => Some(bytes),
        _ => None,
    });
    assert!(first > 2 << 20, "from {first} on");
    done(&backup).unwrap();
    assert!(std::fs::read(&to).unwrap() == bytes);
}

#[test]
fn listening_sides_are_found_by_a_question() {
    // (The UDP port with the same number may be taken by somebody else.)
    let primary: TestLink = std::iter::repeat_with(|| Link::listen(HOME, config("a", None)).unwrap())
        .find(|link: &TestLink| link.is_searchable())
        .unwrap();
    let port = primary.port().unwrap();
    let search = Search::over(port, || vec![(Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST)]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while search.found().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let found = &search.found()[0];
    assert_eq!((found.address, found.port), (Ipv4Addr::LOCALHOST, port));
    assert_eq!(
        (found.machine.as_str(), found.name.as_str(), found.version.as_str()),
        ("a", "Machine a", "1.2.3")
    );
}
