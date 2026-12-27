//! The threads behind a [`crate::Link`]: one that listens or connects, and per connection one that reads and one that
//! writes. None is ever waited for; each ends by itself once the link is closed.

use std::io::{self, ErrorKind};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jq_i18n::Detail;
use socket2::SockRef;

use crate::error::{Lost, PairingError, Refusal};
use crate::files::{Giver, Step, Taker};
use crate::handshake::{self, Asked, Failure, Known, Purpose};
use crate::key::random;
use crate::record::{Joiner, Parts};
use crate::shared::Shared;
use crate::state::Next;
use crate::wire::{Greeting, Opener, Sealer};
use crate::{Event, Hello, Key, Payload, Peer, discovery};

/// How often the listening side looks whether somebody is there.
const LISTEN_EVERY: Duration = Duration::from_millis(20);
/// How long a new connection has to say who it is.
const HANDSHAKE: Duration = Duration::from_secs(4);
/// How many may be about to, in all and from one address.
const MAX_GREETINGS: usize = 12;
const MAX_GREETINGS_EACH: usize = 4;
const DIAL_LIMIT: Duration = Duration::from_secs(2);
/// Between two attempts to connect: doubled each time, up to the second. A refusal does not go away as fast.
const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LONGEST_PAUSE: Duration = Duration::from_secs(2);
const REFUSED_PAUSE: Duration = Duration::from_secs(3);
/// How long a peer may take nothing of what is sent on the control connection.
const PATIENCE: Duration = Duration::from_secs(1);
/// What of a file waits in the system's queue: little, as commands share the network with it.
const FILE_QUEUE: usize = 256 << 10;

/// The listening side's sockets, which its owner closes by taking them out.
pub(crate) type Sockets = Arc<Mutex<Option<Listening>>>;

pub(crate) struct Listening {
    pub tcp: TcpListener,
    /// Without it, the machine is not found by a search but can be connected to.
    pub search: Option<UdpSocket>,
}

pub(crate) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().name(name.to_owned()).spawn(work).map(drop)
}

/// Counts the connections that have not said who they are yet.
struct Slot {
    all: Arc<Mutex<Vec<IpAddr>>>,
    from: IpAddr,
}

impl Slot {
    fn take(all: &Arc<Mutex<Vec<IpAddr>>>, from: IpAddr) -> Option<Self> {
        let mut taken = all.lock().unwrap_or_else(PoisonError::into_inner);
        let each = taken.iter().filter(|address| **address == from).count();
        if taken.len() >= MAX_GREETINGS || each >= MAX_GREETINGS_EACH {
            return None;
        }
        taken.push(from);
        Some(Self { all: all.clone(), from })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut taken = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = taken.iter().position(|address| *address == self.from) {
            taken.swap_remove(place);
        }
    }
}

pub(crate) fn listen<M: Payload, B: Payload + Clone>(shared: &Arc<Shared<M, B>>, sockets: &Sockets) {
    let greetings = Arc::new(Mutex::new(Vec::new()));
    loop {
        let mut came = Vec::new();
        {
            let sockets = sockets.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(Listening { tcp, search }) = sockets.as_ref() else { return };
            while let Ok(one) = tcp.accept() {
                came.push(one);
                if came.len() == MAX_GREETINGS {
                    break;
                }
            }
            if let (Some(search), Ok(address)) = (search, tcp.local_addr()) {
                discovery::answer(search, shared, address.port());
            }
        }
        for (stream, from) in came {
            // (One too many is closed at once.)
            let Some(slot) = Slot::take(&greetings, from.ip()) else { continue };
            let shared = shared.clone();
            let _ = spawn("jq-link", move || came_in(&shared, stream, slot));
        }
        thread::sleep(LISTEN_EVERY);
    }
}

/// A connection on the listening side, from its greeting to its end.
fn came_in<M: Payload, B: Payload + Clone>(shared: &Arc<Shared<M, B>>, stream: TcpStream, slot: Slot) {
    let from = slot.from.to_string();
    let accepted = Greeting::new(stream, HANDSHAKE)
        .map_err(Failure::from)
        .and_then(|new| handshake::accept(new, shared));
    let (known, hello, purpose) = match accepted {
        Ok(Some(Asked { known, hello, purpose })) => (known, hello, purpose),
        Err(Failure::Refused(why)) => {
            shared.with(|state| state.turned_away(from, why, shared.time.now()));
            return;
        }
        // (Pairings are told where they are counted, and whoever says nothing sensible is nobody.)
        Ok(None) | Err(Failure::Pairing(_) | Failure::Io(_)) => return,
    };
    let _ = match purpose {
        Purpose::Files(session) => files_came_in(shared, known, session, slot),
        _ => control_came_in(shared, known, hello, slot),
    };
}

fn control_came_in<M: Payload, B: Payload + Clone>(
    shared: &Arc<Shared<M, B>>,
    mut known: Known,
    hello: Hello,
    slot: Slot,
) -> io::Result<()> {
    let session = random();
    let peer = Peer { hello, address: slot.from.to_string() };
    let closer = closer(&known.greeting.stream)?;
    let taken = shared.with(|state| {
        let own = state.hello.clone();
        state.connect(peer, session, closer, shared.time.now()).map(|id| (id, own))
    });
    let (id, own) = match taken {
        Ok(taken) => taken,
        Err(why) => {
            shared.with(|state| state.turned_away(slot.from.to_string(), why.clone(), shared.time.now()));
            handshake::refuse(known, why);
            return Ok(());
        }
    };
    if handshake::welcome(&mut known, own, session).is_err() {
        shared.with(|state| state.lose(id, Lost::Closed));
        return Ok(());
    }
    drop(slot);
    run_control(shared, id, known);
    Ok(())
}

fn files_came_in<M: Payload, B: Payload + Clone>(
    shared: &Arc<Shared<M, B>>,
    mut known: Known,
    session: [u8; 16],
    slot: Slot,
) -> io::Result<()> {
    let own = shared.lock().hello.clone();
    let current = shared.lock().connection.as_ref().map(|connection| (connection.id, connection.session));
    let Some((id, _)) = current.filter(|(_, current)| *current == session) else {
        handshake::refuse(known, Refusal::Busy);
        return Ok(());
    };
    if handshake::welcome(&mut known, own, session).is_ok() {
        drop(slot);
        run_files(shared, id, known);
    }
    Ok(())
}

/// Ends a connection from any thread: whoever reads or writes on it fails at once.
fn closer(stream: &TcpStream) -> io::Result<Box<dyn Fn() + Send>> {
    let stream = stream.try_clone()?;
    Ok(Box::new(move || {
        let _ = stream.shutdown(Shutdown::Both);
    }))
}

/// Reads and writes on control connection `id` until it is over.
fn run_control<M: Payload, B: Payload + Clone>(shared: &Arc<Shared<M, B>>, id: u64, known: Known) {
    let started = known.split(Some(PATIENCE)).and_then(|(sealer, opener)| {
        let writing = shared.clone();
        spawn("jq-link-send", move || write_control(&writing, id, sealer))?;
        Ok(opener)
    });
    match started {
        Ok(opener) => read_control(shared, id, opener),
        Err(_) => shared.with(|state| state.lose(id, Lost::Closed)),
    }
}

fn write_control<M: Payload, B: Payload + Clone>(shared: &Shared<M, B>, id: u64, mut sealer: Sealer) {
    let mut parts = None;
    loop {
        let next = {
            let mut state = shared.lock();
            let next = state.next(id, &mut parts, shared.time.now());
            if let Next::Wait(time) = next {
                drop(Shared::wait(&shared.work, state, time));
                continue;
            }
            next
        };
        let sent = match next {
            Next::Record(record) => sealer.send(&record),
            Next::Encode { message, report } => {
                parts = Parts::new(&message, report);
                if parts.is_none() {
                    // Too long: left out it would be missed without anybody knowing.
                    shared.with(|state| state.lose(id, Lost::Broken));
                }
                continue;
            }
            Next::Bye(record) => {
                let _ = sealer.send(&record);
                // The peer closes it once it has read this far.
                let _ = sealer.stream.shutdown(Shutdown::Write);
                return;
            }
            Next::Wait(_) => continue,
            Next::Gone => return,
        };
        if let Err(e) = sent {
            let slow = matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut);
            shared.with(|state| state.lose(id, if slow { Lost::TooSlow } else { Lost::Closed }));
            return;
        }
    }
}

fn read_control<M: Payload, B: Payload + Clone>(shared: &Shared<M, B>, id: u64, mut opener: Opener) {
    let mut joiner = Joiner::default();
    loop {
        let arrived = match opener.read() {
            Ok(Some(record)) => {
                // Before it is decoded, as heartbeats compare the clocks.
                let now = shared.time.now();
                joiner.take(record).map(|arrived| Some((arrived, now)))
            }
            Ok(None) => Ok(None),
            Err(e) if e.kind() == ErrorKind::InvalidData => Err(Lost::Broken),
            Err(_) => Err(Lost::Closed),
        };
        let goes_on = shared.with(|state| {
            match arrived {
                Ok(Some((arrived, now))) => state.arrived(id, arrived, now),
                Ok(None) => state.check(id, shared.time.now()),
                Err(why) => state.lose(id, why),
            }
            state.is_connected(id)
        });
        if !goes_on {
            return;
        }
    }
}

/// Reads and writes on the connection for files beside control connection `id`, until either is over.
fn run_files<M: Payload, B: Payload + Clone>(shared: &Arc<Shared<M, B>>, id: u64, known: Known) {
    let stream = &known.greeting.stream;
    let _ = SockRef::from(stream).set_send_buffer_size(FILE_QUEUE);
    let Ok(closer) = closer(stream) else { return };
    // It may wait as long as the peer likes: whether that is there shows on the control connection.
    let Ok((sealer, opener)) = known.split(None) else { return };
    let line = shared.with(|state| state.is_connected(id).then(|| state.files.connected(closer)));
    let Some(line) = line else { return };
    let writing = shared.clone();
    if spawn("jq-link-files", move || write_files(&writing, line, sealer)).is_ok() {
        read_files(shared, line, opener);
    }
    shared.with(|state| state.lose_line(line));
}

fn write_files<M: Payload, B: Payload + Clone>(shared: &Shared<M, B>, line: u64, mut sealer: Sealer) {
    let mut giver = Giver::new(line, shared.time.now());
    loop {
        match giver.next(shared, shared.time.now()) {
            Step::Send(record) => {
                if sealer.send(&record).is_err() {
                    shared.with(|state| state.lose_line(line));
                    return;
                }
            }
            Step::Wait(time) => {
                let state = shared.lock();
                // (Something may have come since; then this wait is short of it, and no longer than that.)
                if state.files.has_work(line) {
                    continue;
                }
                drop(Shared::wait(&shared.file_work, state, time));
            }
            Step::Gone => return,
        }
    }
}

fn read_files<M: Payload, B: Payload + Clone>(shared: &Shared<M, B>, line: u64, mut opener: Opener) {
    let mut taker = Taker::new(line, shared.time.now());
    loop {
        let state = shared.lock();
        if !state.files.is_connected(line) {
            break;
        }
        let delay = taker.delay(state.files.rate, shared.time.now());
        if !delay.is_zero() {
            drop(Shared::wait(&shared.file_work, state, delay));
            continue;
        }
        drop(state);
        match opener.read() {
            Ok(Some(record)) => {
                if taker.take(shared, record, shared.time.now()).is_err() {
                    break;
                }
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
    taker.leave(shared);
}

/// Whom the connecting side is to reach.
#[derive(Clone)]
pub(crate) struct Target {
    pub host: String,
    pub port: u16,
}

impl Target {
    /// A connection to the first of its addresses that answers.
    fn dial(&self) -> Result<Greeting, Failure> {
        let mut last = io::Error::from(ErrorKind::NotFound);
        for address in (self.host.as_str(), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, DIAL_LIMIT) {
                Ok(stream) => return Ok(Greeting::new(stream, HANDSHAKE)?),
                Err(e) => last = e,
            }
        }
        Err(last.into())
    }
}

enum Task {
    Pair(String),
    Connect(Key),
}

/// What the connecting side has last told of not getting through.
#[derive(PartialEq)]
enum Trouble {
    Refused(Refusal),
    Unreachable(String),
}

pub(crate) fn connect<M: Payload, B: Payload + Clone>(shared: &Arc<Shared<M, B>>, target: &Target) {
    let mut pause = FIRST_PAUSE;
    let mut told = None;
    while let Some((task, version, hello)) = next_task(shared) {
        let key = match task {
            Task::Pair(code) => {
                pair(shared, target, &version, &code, hello);
                (pause, told) = (FIRST_PAUSE, None);
                continue;
            }
            Task::Connect(key) => key,
        };
        let connected = target.dial().and_then(|greeting| {
            let (known, theirs, session) =
                handshake::connect(greeting, &version, &key, hello, Purpose::Control)?;
            let peer = Peer { hello: theirs, address: handshake::address_of(&known.greeting) };
            let closer = closer(&known.greeting.stream)?;
            let id = shared.with(|state| {
                // Another pairing may have begun meanwhile.
                if state.pair_with.is_some() || state.key.as_ref() != Some(&key) {
                    return Err(Failure::Io(ErrorKind::Interrupted.into()));
                }
                state.connect(peer, session, closer, shared.time.now()).map_err(Failure::Refused)
            })?;
            Ok((known, id, session))
        });
        let trouble = match connected {
            Ok((known, id, session)) => {
                (pause, told) = (FIRST_PAUSE, None);
                let (files, target, key, version) =
                    (shared.clone(), target.clone(), key.clone(), version.clone());
                let _ = spawn("jq-link-files", move || {
                    connect_files(&files, &target, id, &key, &version, session)
                });
                run_control(shared, id, known);
                continue;
            }
            Err(Failure::Refused(why)) => Trouble::Refused(why),
            Err(Failure::Io(e)) => Trouble::Unreachable(e.to_string()),
            Err(Failure::Pairing(_)) => Trouble::Refused(Refusal::NotPaired),
        };
        let time = if matches!(trouble, Trouble::Refused(_)) { REFUSED_PAUSE } else { pause };
        let deadline = Instant::now() + time;
        pause = (2 * pause).min(LONGEST_PAUSE);
        if told.as_ref() != Some(&trouble) {
            shared.with(|state| {
                state.tell(match &trouble {
                    Trouble::Refused(why) => Event::Refused { from: None, why: why.clone() },
                    Trouble::Unreachable(error) => Event::Unreachable(Detail::text(error)),
                });
            });
            told = Some(trouble);
        }
        let mut state = shared.lock();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if state.closed.is_some() || state.pair_with.is_some() || state.key.as_ref() != Some(&key) {
                break;
            }
            state = Shared::wait(&shared.work, state, left);
        }
    }
}

/// Waits for something to do; `None` once the link is closed.
fn next_task<M, B>(shared: &Shared<M, B>) -> Option<(Task, String, Hello)> {
    let mut state = shared.lock();
    loop {
        if state.closed.is_some() {
            return None;
        }
        let code = state.pair_with.take();
        if let Some(task) = code.map(Task::Pair).or_else(|| state.key.clone().map(Task::Connect)) {
            return Some((task, state.version.clone(), state.hello.clone()));
        }
        state = Shared::wait(&shared.work, state, Duration::from_secs(1));
    }
}

fn pair<M: Payload, B: Payload>(
    shared: &Shared<M, B>,
    target: &Target,
    version: &str,
    code: &str,
    hello: Hello,
) {
    let result = target
        .dial()
        .map_err(|failure| match failure {
            Failure::Io(e) => {
                Failure::Pairing(PairingError::Unreachable { error: Detail::text(e.to_string()) })
            }
            other => other,
        })
        .and_then(|greeting| {
            let address = handshake::address_of(&greeting);
            let (key, hello) = handshake::pair(greeting, version, code, hello)?;
            Ok((key, Peer { hello, address }))
        });
    shared.with(|state| match result {
        Ok((key, peer)) => state.paired(key, peer),
        Err(failure) => state.tell(Event::PairingFailed(match failure {
            Failure::Pairing(error) => error,
            Failure::Refused(why) => PairingError::Refused { why },
            Failure::Io(_) => PairingError::Cut,
        })),
    });
}

/// Keeps a connection for files beside control connection `id`.
fn connect_files<M: Payload, B: Payload + Clone>(
    shared: &Arc<Shared<M, B>>,
    target: &Target,
    id: u64,
    key: &Key,
    version: &str,
    session: [u8; 16],
) {
    while shared.lock().is_connected(id) {
        let hello = shared.lock().hello.clone();
        let connected = target
            .dial()
            .and_then(|greeting| handshake::connect(greeting, version, key, hello, Purpose::Files(session)));
        if let Ok((known, ..)) = connected {
            run_files(shared, id, known);
        }
        // (Woken by whatever happens meanwhile, but each attempt waits its time.)
        let again = Instant::now() + FIRST_PAUSE;
        let mut state = shared.lock();
        while let Some(left) = again.checked_duration_since(Instant::now()) {
            if !state.is_connected(id) || state.closed.is_some() {
                return;
            }
            state = Shared::wait(&shared.file_work, state, left);
        }
    }
}
