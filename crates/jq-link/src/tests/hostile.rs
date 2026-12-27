//! Peers that do not keep to the rules.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use super::*;
use crate::Payload;
use crate::clock::Stamp;
use crate::error::{Lost, Refusal};
use crate::handshake::{self, Purpose};
use crate::record::{self, Beat};
use crate::wire::{Greeting, Opener, Sealer};

fn dial(link: &TestLink) -> TcpStream {
    TcpStream::connect(("127.0.0.1", link.port().unwrap())).unwrap()
}

/// A peer with the right key that is driven by hand.
fn known(link: &TestLink, key: &Key) -> (Sealer, Opener) {
    let greeting = Greeting::new(dial(link), Duration::from_secs(5)).unwrap();
    let hello = config("b", None).hello;
    let (known, ..) = handshake::connect(greeting, "1.2.3", key, hello, Purpose::Control).unwrap();
    known.split(Some(Duration::from_secs(1))).unwrap()
}

fn listening() -> (TestLink, Key) {
    let key = Key::random();
    (Link::listen(HOME, config("a", Some(&key))).unwrap(), key)
}

fn encoded<T: Payload>(value: &T) -> Vec<u8> {
    record::encode(value).unwrap()
}

#[test]
fn a_peer_that_does_not_read_is_cut_off_without_holding_anybody_up() {
    let (primary, key) = listening();
    let (mut sealer, _opener) = known(&primary, &key);
    connected(&primary);
    // It still says that it is there.
    let beats = std::thread::spawn(move || {
        let beat = record::beat(&Beat { sent: Stamp(0), heard: None, idle: 0, value: 0u32 }).unwrap();
        while sealer.send(&beat).is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut slowest = Duration::ZERO;
    let started = Instant::now();
    let why = loop {
        assert!(started.elapsed() < Duration::from_secs(20));
        let text = "x".repeat(50_000);
        let before = Instant::now();
        primary.send(text);
        slowest = slowest.max(before.elapsed());
        if let Some(Event::Lost(why)) = primary.poll().pop() {
            break why;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(why, Lost::TooSlow);
    assert!(slowest < Duration::from_millis(100), "{slowest:?}");
    beats.join().unwrap();
}

#[test]
fn a_silent_peer_is_lost_after_a_second() {
    let (primary, key) = listening();
    let _quiet = known(&primary, &key);
    connected(&primary);
    let started = Instant::now();
    assert_eq!(lost(&primary), Lost::Silent);
    assert!((0.8..3.0).contains(&started.elapsed().as_secs_f64()), "{:?}", started.elapsed());
}

#[test]
fn a_crashed_peer_is_lost_at_once_and_nonsense_ends_the_link() {
    let (primary, key) = listening();
    let (sealer, _opener) = known(&primary, &key);
    connected(&primary);
    let started = Instant::now();
    sealer.stream.shutdown(Shutdown::Both).unwrap();
    assert_eq!(lost(&primary), Lost::Closed);
    assert!(started.elapsed() < Duration::from_millis(500));
    for nonsense in [vec![], vec![99], vec![2, 0xc1], vec![0, 0xff, 0xff]] {
        let (mut sealer, _opener) = known(&primary, &key);
        connected(&primary);
        sealer.send(&nonsense).unwrap();
        assert_eq!(lost(&primary), Lost::Broken, "{nonsense:?}");
    }
    // A frame the key was not used for.
    let (mut sealer, _opener) = known(&primary, &key);
    connected(&primary);
    sealer.stream.write_all(&[0, 20]).unwrap();
    sealer.stream.write_all(&[7; 20]).unwrap();
    assert_eq!(lost(&primary), Lost::Broken);
}

#[test]
fn an_owner_that_takes_nothing_does_not_fill_the_memory() {
    let (primary, key) = listening();
    let (mut sealer, _opener) = known(&primary, &key);
    connected(&primary);
    let message = [&[2], &encoded(&"x".to_owned())[..]].concat();
    while sealer.send(&message).is_ok() {}
    let events = primary.poll();
    assert!(matches!(events.last(), Some(Event::Lost(Lost::Overrun | Lost::Closed))), "{:?}", events.last());
    assert!(events.len() < 5000);
}

#[test]
fn strangers_get_nothing_and_leave_room_for_the_peer() {
    let (primary, key) = listening();
    // Far more than may be about to say who they are; most say nothing, some nonsense.
    let mut random = fastrand::Rng::with_seed(3);
    let mut strangers: Vec<TcpStream> = (0..40).map(|_| dial(&primary)).collect();
    for stranger in strangers.iter_mut().step_by(2) {
        let nonsense: Vec<u8> = (0..random.usize(1..400)).map(|_| random.u8(..)).collect();
        let _ = stranger.write_all(&nonsense);
    }
    // One says the right version and then nothing sensible.
    let mut knows = dial(&primary);
    let _ = knows.write_all(b"jQL1\x00\x051.2.3\xff\xff");
    let backup: TestLink =
        Link::connect("127.0.0.1", primary.port().unwrap(), config("b", Some(&key))).unwrap();
    connected(&backup);
    for mut stranger in strangers {
        stranger.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut got = Vec::new();
        // (Closed, one way or the other.)
        let _ = stranger.read_to_end(&mut got);
        assert!(got.is_empty() || got == b"jQL1\x00\x051.2.3", "{got:?}");
    }
    assert!(primary.peer().is_some());
}

#[test]
fn refusals_are_told_now_and_then_only() {
    let (primary, _) = listening();
    for i in 0..30 {
        let mut stranger = dial(&primary);
        let version = format!("9.9.{i:02}");
        stranger.write_all(&[b"jQL1\x00\x06", version.as_bytes()].concat()).unwrap();
        let _ = stranger.read_to_end(&mut Vec::new());
    }
    std::thread::sleep(Duration::from_millis(100));
    let events = primary.poll();
    let told = matches!(&events[..], [Event::Refused { why: Refusal::Version { .. }, .. }]);
    assert!(told, "{events:?}");
}

#[test]
fn a_short_question_is_not_answered() {
    let primary: TestLink = std::iter::repeat_with(|| listening().0).find(TestLink::is_searchable).unwrap();
    let socket = UdpSocket::bind(HOME).unwrap();
    socket.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    socket.send_to(b"jQL?12345678", ("127.0.0.1", primary.port().unwrap())).unwrap();
    assert!(socket.recv_from(&mut [0; 600]).is_err());
}

#[test]
fn an_intruder_in_the_handshake_learns_nothing_to_try_codes_on() {
    let primary: TestLink = Link::listen(HOME, config("a", None)).unwrap();
    primary.start_pairing();
    // Breaking off before the code is shown to be known costs no attempt, and gives no answer to one.
    for _ in 0..10 {
        let mut stranger = dial(&primary);
        stranger.write_all(b"jQL1\x01\x051.2.3\x00\x03abc").unwrap();
        let _ = stranger.shutdown(Shutdown::Write);
        let _ = stranger.read_to_end(&mut Vec::new());
    }
    assert!(primary.is_pairing());
}
