//! With the simulated network, where time passes only when told.

use super::*;
use crate::error::{FileError, Lost, PairingError, Refusal};
use crate::sim::{Machine, Network};
use crate::{Opener, SILENCE};

type TestNetwork = Network<String, u32>;

const PORT: u16 = 1;
const MOMENT: Duration = Duration::from_millis(300);

fn network() -> (TestNetwork, Machine<String, u32>, Machine<String, u32>) {
    let network = Network::new(Instant::now(), 5);
    let (one, other) = (network.machine("one"), network.machine_with_clock("other", 40_000_000, 60));
    (network, one, other)
}

fn links(
    network: &TestNetwork,
    one: &Machine<String, u32>,
    other: &Machine<String, u32>,
) -> (TestLink, TestLink) {
    let key = Key::random();
    let primary = one.listen(([0, 0, 0, 0], PORT).into(), config("a", Some(&key))).unwrap();
    let backup = other.connect("one", PORT, config("b", Some(&key))).unwrap();
    network.advance(MOMENT);
    assert!(matches!(primary.poll()[..], [Event::Connected(_)]));
    assert!(matches!(backup.poll()[..], [Event::Connected(_)]));
    (primary, backup)
}

/// Lets `time` pass with both owners polling, and gives what they were told.
fn pass(network: &TestNetwork, links: [&TestLink; 2], time: Duration) -> [Vec<TestEvent>; 2] {
    let mut told = [Vec::new(), Vec::new()];
    for _ in 0..time.as_millis().div_ceil(10) {
        network.advance(Duration::from_millis(10));
        for (told, link) in told.iter_mut().zip(links) {
            told.extend(link.poll());
        }
    }
    told
}

#[test]
fn a_message_takes_as_long_as_the_way() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    network.set_delay(Duration::from_millis(5), Duration::ZERO);
    primary.send("go".into());
    network.advance(Duration::from_millis(5));
    assert_eq!(backup.poll(), []);
    network.advance(Duration::from_millis(2));
    assert_eq!(backup.poll(), [Event::Message("go".into())]);
}

#[test]
fn only_the_latest_report_counts_and_the_order_stays() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    let sent = |text: &str| assert!(primary.send(text.into()));
    primary.report("report 1".into());
    sent("go 1");
    primary.report("report 2".into());
    sent("go 2");
    network.advance(MOMENT);
    // One the owner has not polled yet is replaced as well.
    sent("go 3");
    primary.report("report 3".into());
    network.advance(MOMENT);
    let came: Vec<String> = backup
        .poll()
        .into_iter()
        .map(|event| match event {
            Event::Message(message) => message,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(came, ["go 1", "go 2", "go 3", "report 3"]);
}

#[test]
fn the_clocks_are_compared_under_jitter_and_drift() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    network.set_delay(Duration::from_micros(200), Duration::from_millis(8));
    for _ in 0..60 {
        pass(&network, [&primary, &backup], Duration::from_secs(1));
        let now = network.now();
        let there = backup.instant(primary.stamp(now)).unwrap();
        let apart = there.max(now) - there.min(now);
        // (The simulated clock moves in steps of a millisecond.)
        assert!(apart < Duration::from_millis(3), "{apart:?} {:?}", backup.clock());
    }
    assert!(backup.clock().unwrap().offset < -39_000_000);
}

#[test]
fn a_stall_is_silence_and_what_comes_after_is_a_new_connection() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    network.stall(true);
    let short = SILENCE - Duration::from_millis(200);
    assert_eq!(pass(&network, [&primary, &backup], short), [vec![], vec![]]);
    network.stall(false);
    assert_eq!(pass(&network, [&primary, &backup], MOMENT), [vec![], vec![]], "it outlasts a short one");
    network.stall(true);
    primary.send("into the void".into());
    let told = pass(&network, [&primary, &backup], 2 * SILENCE);
    assert_eq!(told[0], [Event::Lost(Lost::Silent)]);
    assert!(matches!(told[1][..], [Event::Lost(Lost::Silent), Event::Unreachable(_)]), "{told:?}");
    assert!(!primary.send("nobody".into()));
    network.stall(false);
    let told = pass(&network, [&primary, &backup], SILENCE);
    assert!(told.iter().all(|told| matches!(told[..], [Event::Connected(_)])), "{told:?}");
}

#[test]
fn a_crash_is_told_at_once_and_a_power_cut_by_silence() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    primary.send("last".into());
    network.advance(Duration::from_millis(1));
    one.crash();
    let told = pass(&network, [&primary, &backup], Duration::from_millis(20));
    assert_eq!(told[1][..2], [Event::Message("last".into()), Event::Lost(Lost::Closed)]);
    assert!(told[0].is_empty());
    drop((primary, backup));
    let (primary, backup) = links(&network, &one, &other);
    one.power_off();
    assert!(pass(&network, [&primary, &backup], SILENCE / 2)[1].is_empty());
    assert_eq!(pass(&network, [&primary, &backup], SILENCE)[1][0], Event::Lost(Lost::Silent));
}

#[test]
fn a_dropped_link_says_goodbye_and_a_cut_one_comes_back() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    network.cut();
    let told = pass(&network, [&primary, &backup], MOMENT);
    assert_eq!(told[0], [Event::Lost(Lost::Closed)]);
    network.rejoin();
    let told = pass(&network, [&primary, &backup], MOMENT);
    assert!(told.iter().all(|told| matches!(told[..], [Event::Connected(_)])), "{told:?}");
    drop(primary);
    network.advance(MOMENT);
    assert_eq!(backup.poll()[0], Event::Lost(Lost::Left));
}

#[test]
fn pairing_and_refusals_are_as_over_the_network() {
    let (network, one, other) = network();
    let primary = one.listen(([0, 0, 0, 0], PORT).into(), config("a", None)).unwrap();
    let backup = other.connect("one", PORT, config("b", Some(&Key::random()))).unwrap();
    let told = pass(&network, [&primary, &backup], SILENCE);
    for told in told {
        assert!(matches!(told[..], [Event::Refused { why: Refusal::NotPaired, .. }]), "{told:?}");
    }
    let code = primary.start_pairing();
    backup.pair("wrong");
    let told = pass(&network, [&primary, &backup], MOMENT);
    assert_eq!(told[1][0], Event::PairingFailed(PairingError::WrongCode { left: 2 }));
    backup.pair(&code);
    let told = pass(&network, [&primary, &backup], MOMENT);
    for told in told {
        assert!(matches!(told[..], [Event::Paired { .. }, Event::Connected(_)]), "{told:?}");
    }
}

#[test]
fn a_file_passes_and_a_paused_one_waits() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    let (path, bytes, hash) = file("file.wav", 1 << 20);
    let to = path.with_file_name("part");
    primary.set_file_rate(100 << 10);
    let id = fetch(&backup, "file", &to, Some(hash));
    network.advance(MOMENT);
    let [Event::FileWanted { id: wanted, .. }] = primary.poll()[..] else { panic!() };
    primary.serve(wanted, Some(path));
    let told = pass(&network, [&primary, &backup], Duration::from_secs(5));
    let come = to.metadata().unwrap().len();
    assert!((400 << 10..600 << 10).contains(&come), "{come} in 5 s");
    assert!(matches!(told[1].last(), Some(Event::FileProgress { .. })));
    let told = pass(&network, [&primary, &backup], Duration::from_secs(6));
    assert_eq!(told[1].last(), Some(&Event::FileDone { id, size: 1 << 20, sha256: hash }));
    assert!(std::fs::read(&to).unwrap() == bytes);
}

#[test]
fn what_cannot_be_given_is_told() {
    let (network, one, other) = network();
    let (primary, backup) = links(&network, &one, &other);
    let (path, ..) = file("file.wav", 1000);
    let folder = path.parent().unwrap();
    let answers = [None, Some(folder.join("missing")), Some(folder.to_owned()), Some(path.clone())];
    for (i, answer) in answers.into_iter().enumerate() {
        // The last cannot be written.
        let to = if i == 3 { folder.join("no/folder") } else { folder.join("part") };
        fetch(&backup, "file", &to, None);
        network.advance(MOMENT);
        let [Event::FileWanted { id, .. }] = primary.poll()[..] else { panic!() };
        primary.serve(id, answer);
        network.advance(MOMENT);
        let events = backup.poll();
        let [Event::FileFailed { error, .. }] = &events[..] else { panic!("{events:?}") };
        let right = match i {
            0 | 2 => *error == FileError::NotOffered,
            1 => matches!(error, FileError::Unreadable { .. }),
            _ => matches!(error, FileError::Unwritable { .. }),
        };
        assert!(right, "{i}: {error:?}");
    }
}
