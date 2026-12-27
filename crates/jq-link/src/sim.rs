//! A simulated network for tests: links that behave as those over TCP, from the same state and the same records, but
//! in one process, without threads, and by a clock the test moves ([`Network::advance`]). Nothing happens between two
//! calls of it. The network can be slow, uneven, silent or cut, and machines can crash or lose power.

use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jq_i18n::Detail;

use crate::clock::micros;
use crate::error::{Lost, PairingError, Refusal};
use crate::files::{Giver, Step, Taker};
use crate::key::random;
use crate::link::{Link, Opener};
use crate::record::{Joiner, Parts};
use crate::shared::{Shared, Time};
use crate::state::{Next, State};
use crate::{Config, Event, Key, Payload, Peer};

/// The clock moves in steps of this many microseconds.
const STEP: i64 = 1000;
/// How many records of each kind an end sends in one step: some 1 GB/s.
const RECORDS: usize = 16;
/// Between two attempts to connect, in microseconds.
const PAUSE: i64 = 250_000;

type Arced<M, B> = Arc<Shared<M, B>>;

/// The network; clones are the same one.
pub struct Network<M, B> {
    inner: Arc<Mutex<Inner<M, B>>>,
}

impl<M, B> Clone for Network<M, B> {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone() }
    }
}

/// A machine on it, on which links are opened. Its clock can be off.
pub struct Machine<M, B> {
    network: Network<M, B>,
    host: String,
    offset: i64,
    drift: i64,
}

struct Inner<M, B> {
    epoch: Instant,
    now: Arc<AtomicI64>,
    random: fastrand::Rng,
    delay: i64,
    jitter: i64,
    up: bool,
    stalled: bool,
    nodes: Vec<Node<M, B>>,
    lines: Vec<Line<M, B>>,
}

/// An open link.
struct Node<M, B> {
    shared: Arced<M, B>,
    host: String,
    role: Role,
}

enum Role {
    Listening { port: u16 },
    Connecting { host: String, port: u16, again: i64, told: Option<Trouble> },
}

#[derive(Clone, PartialEq)]
enum Trouble {
    Refused(Refusal),
    Unreachable,
}

/// A connection: its two ends.
struct Line<M, B> {
    ends: [End<M, B>; 2],
}

struct End<M, B> {
    shared: Arced<M, B>,
    id: u64,
    /// The power is gone: neither sends nor receives.
    dead: bool,
    parts: Option<Parts>,
    joiner: Joiner,
    file_line: u64,
    giver: Giver,
    taker: Taker,
    /// On the way to this end, with when they arrive.
    coming: VecDeque<(i64, Vec<u8>)>,
    files_coming: VecDeque<(i64, Vec<u8>)>,
}

impl<M: Payload, B: Payload + Clone> Network<M, B> {
    /// Without any delay at first. `seed`: of the jitter.
    pub fn new(epoch: Instant, seed: u64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                epoch,
                now: Arc::default(),
                random: fastrand::Rng::with_seed(seed),
                delay: 0,
                jitter: 0,
                up: true,
                stalled: false,
                nodes: Vec::new(),
                lines: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<M, B>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn machine(&self, host: &str) -> Machine<M, B> {
        self.machine_with_clock(host, 0, 0)
    }

    /// A machine whose clock is off by `offset` microseconds and gains `drift` millionths.
    pub fn machine_with_clock(&self, host: &str, offset: i64, drift: i64) -> Machine<M, B> {
        Machine { network: self.clone(), host: host.to_owned(), offset, drift }
    }

    pub fn now(&self) -> Instant {
        let inner = self.lock();
        inner.epoch + Duration::from_micros(inner.now.load(Ordering::Relaxed) as u64)
    }

    /// Lets time pass, with all that the links do in it.
    pub fn advance(&self, time: Duration) {
        let mut inner = self.lock();
        let end = inner.now.load(Ordering::Relaxed) + micros(time);
        while inner.now.load(Ordering::Relaxed) < end {
            let step = STEP.min(end - inner.now.load(Ordering::Relaxed));
            inner.now.fetch_add(step, Ordering::Relaxed);
            inner.step();
        }
    }

    /// Each way takes `delay` and up to `jitter` more. Nothing overtakes what was sent before.
    pub fn set_delay(&self, delay: Duration, jitter: Duration) {
        let mut inner = self.lock();
        inner.delay = micros(delay);
        inner.jitter = micros(jitter);
    }

    /// While `stalled` nothing arrives, and nobody is told: as if a cable was pulled. What is on its way arrives later
    /// if the link outlasts it.
    pub fn stall(&self, stalled: bool) {
        self.lock().stalled = stalled;
    }

    /// All connections end at once, and there are none until [`Self::rejoin`].
    pub fn cut(&self) {
        let mut inner = self.lock();
        inner.up = false;
        for mut line in std::mem::take(&mut inner.lines) {
            line.ends.iter_mut().for_each(|end| end.lose(Lost::Closed));
        }
    }

    pub fn rejoin(&self) {
        let mut inner = self.lock();
        inner.up = true;
        inner.stalled = false;
    }
}

impl<M: Payload, B: Payload + Clone> Machine<M, B> {
    fn open(&self, role: Role, config: Config<B>) -> Link<M, B> {
        let mut inner = self.network.lock();
        let time = Time::Given {
            epoch: inner.epoch,
            now: inner.now.clone(),
            offset: self.offset,
            drift: self.drift,
        };
        let wake = config.wake.clone();
        let state = State::new(config, time.now());
        let shared = Shared::new(state, time, wake);
        inner.nodes.push(Node { shared: shared.clone(), host: self.host.clone(), role });
        Link::simulated(shared)
    }

    /// The program is gone from one moment to the next, which the system tells the other side. What links there were
    /// do nothing any more; new ones are those of a new start.
    pub fn crash(&self) {
        self.end(false);
    }

    /// The machine is gone, and nobody tells the other side.
    pub fn power_off(&self) {
        self.end(true);
    }

    fn end(&self, silently: bool) {
        let mut inner = self.network.lock();
        let (gone, stay) = std::mem::take(&mut inner.nodes)
            .into_iter()
            .partition(|node: &Node<M, B>| node.host == self.host);
        inner.nodes = stay;
        for Node { shared, .. } in gone {
            for end in inner.lines.iter_mut().flat_map(|line| &mut line.ends) {
                end.dead |= silently && Arc::ptr_eq(&end.shared, &shared);
            }
            shared.with(|state| {
                state.closed.get_or_insert(shared.time.now());
                state.disconnect(Lost::Closed);
            });
        }
    }
}

impl<M: Payload, B: Payload + Clone> Opener<M, B> for Machine<M, B> {
    /// `at`: only the port counts.
    fn listen(&self, at: SocketAddr, config: Config<B>) -> io::Result<Link<M, B>> {
        let taken = self.network.lock().nodes.iter().any(|node| {
            let same = matches!(node.role, Role::Listening { port } if port == at.port());
            same && node.host == self.host && node.shared.lock().closed.is_none()
        });
        if taken {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        Ok(self.open(Role::Listening { port: at.port() }, config))
    }

    /// `host`: the name of another machine.
    fn connect(&self, host: &str, port: u16, config: Config<B>) -> io::Result<Link<M, B>> {
        Ok(self.open(Role::Connecting { host: host.to_owned(), port, again: 0, told: None }, config))
    }
}

impl<M: Payload, B: Payload + Clone> Inner<M, B> {
    fn step(&mut self) {
        self.nodes.retain(|node| {
            let state = node.shared.lock();
            state.closed.is_none() || state.connection.is_some()
        });
        self.connect();
        let now = self.now.load(Ordering::Relaxed);
        for line in &mut self.lines {
            for i in [0, 1] {
                let at =
                    now + self.delay + if self.jitter > 0 { self.random.i64(0..=self.jitter) } else { 0 };
                let (records, files) = line.ends[i].send();
                let other = &mut line.ends[1 - i];
                for (queue, sent) in [(&mut other.coming, records), (&mut other.files_coming, files)] {
                    let at = queue.back().map_or(at, |(last, _)| at.max(*last));
                    queue.extend(sent.into_iter().map(|record| (at, record)));
                }
            }
            for i in [0, 1] {
                if !self.stalled {
                    line.ends[i].receive(now);
                }
                line.ends[i].check();
                let other = &line.ends[1 - i];
                // The end of a connection comes after what was sent on it.
                if !self.stalled && !other.dead && !other.is_there() && line.ends[i].coming.is_empty() {
                    line.ends[i].lose(Lost::Closed);
                }
            }
        }
        self.lines.retain(|line| line.ends.iter().any(End::is_there));
    }

    fn connect(&mut self) {
        let now = self.now.load(Ordering::Relaxed);
        for i in 0..self.nodes.len() {
            let node = &self.nodes[i];
            let Role::Connecting { host, port, again, told } = &node.role else { continue };
            let shared = node.shared.clone();
            let (code, key) = {
                let mut state = shared.lock();
                if state.connection.is_some() || state.closed.is_some() {
                    continue;
                }
                (state.pair_with.take(), state.key.clone())
            };
            if code.is_none() && (now < *again || key.is_none()) {
                continue;
            }
            let reached = self.nodes.iter().find(|other| {
                let listens = matches!(&other.role, Role::Listening { port: at } if at == port);
                listens && other.host == *host && other.shared.lock().closed.is_none()
            });
            let reached = reached.filter(|_| self.up && !self.stalled).map(|other| other.shared.clone());
            let peers = [
                peer(&shared, &node.host),
                reached.as_ref().map_or_else(|| peer(&shared, host), |other| peer(other, host)),
            ];
            let mut told = told.clone();
            if let Some(code) = code {
                pair(&shared, reached.as_ref(), &code, peers);
                told = None;
            } else {
                let result = match &reached {
                    None => Err(Trouble::Unreachable),
                    Some(other) => meet(&shared, other, key, peers).map_err(Trouble::Refused),
                };
                match result {
                    Ok(line) => {
                        self.lines.push(line);
                        told = None;
                    }
                    Err(trouble) if told.as_ref() != Some(&trouble) => {
                        shared.with(|state| {
                            state.tell(match &trouble {
                                Trouble::Refused(why) => Event::Refused { from: None, why: why.clone() },
                                Trouble::Unreachable => Event::Unreachable(Detail::text("unreachable")),
                            });
                        });
                        told = Some(trouble);
                    }
                    Err(_) => {}
                }
            }
            if let Role::Connecting { again, told: last, .. } = &mut self.nodes[i].role {
                *again = now + PAUSE;
                *last = told;
            }
        }
    }
}

fn peer<M, B>(shared: &Shared<M, B>, host: &str) -> Peer {
    Peer { hello: shared.lock().hello.clone(), address: host.to_owned() }
}

/// The versions, and then whether both are different machines.
fn compare<M, B>(
    connecting: &Shared<M, B>,
    listening: &Shared<M, B>,
    peers: &[Peer; 2],
) -> Result<(), Refusal> {
    let (own, theirs) = (connecting.lock().version.clone(), listening.lock().version.clone());
    if own != theirs {
        let why = Refusal::Version { theirs: own };
        listening.with(|state| state.turned_away(peers[0].address.clone(), why, listening.time.now()));
        return Err(Refusal::Version { theirs });
    }
    if peers[0].hello.machine == peers[1].hello.machine {
        return Err(Refusal::SameMachine);
    }
    Ok(())
}

fn pair<M, B>(connecting: &Shared<M, B>, listening: Option<&Arced<M, B>>, code: &str, peers: [Peer; 2]) {
    let result = match listening {
        None => Err(PairingError::Unreachable { error: Detail::text("unreachable") }),
        Some(listening) => compare(connecting, listening, &peers)
            .map_err(|why| PairingError::Refused { why })
            .and_then(|()| {
                let shown = listening.lock().code.as_ref().map(|code| code.digits.clone());
                let shown = shown.ok_or(PairingError::NotOpen)?;
                listening.with(|state| state.code_tried(&shown, shown == code))
            }),
    };
    if let Err(error) = result {
        connecting.with(|state| state.tell(Event::PairingFailed(error)));
        return;
    }
    let key = Key::random();
    let [own, theirs] = peers;
    connecting.with(|state| state.paired(key.clone(), theirs));
    if let Some(listening) = listening {
        listening.with(|state| state.paired(key, own));
    }
}

fn meet<M: Payload, B: Payload + Clone>(
    connecting: &Arced<M, B>,
    listening: &Arced<M, B>,
    key: Option<Key>,
    peers: [Peer; 2],
) -> Result<Line<M, B>, Refusal> {
    compare(connecting, listening, &peers)?;
    let session = random();
    let [own, theirs] = peers;
    let from = own.address.clone();
    let now = listening.time.now();
    let met = {
        let known = listening.lock().key.clone();
        match known {
            None => Err(Refusal::NotPaired),
            Some(known) if Some(&known) != key.as_ref() => Err(Refusal::WrongKey),
            Some(_) => listening.with(|state| state.connect(own, session, Box::new(|| {}), now)),
        }
    };
    let there = met.inspect_err(|why| {
        listening.with(|state| state.turned_away(from, why.clone(), now));
    })?;
    let here =
        connecting.with(|state| state.connect(theirs, session, Box::new(|| {}), connecting.time.now()))?;
    Ok(Line { ends: [End::new(connecting.clone(), here), End::new(listening.clone(), there)] })
}

impl<M: Payload, B: Payload + Clone> End<M, B> {
    fn new(shared: Arced<M, B>, id: u64) -> Self {
        let now = shared.time.now();
        let file_line = shared.with(|state| state.files.connected(Box::new(|| {})));
        Self {
            shared,
            id,
            dead: false,
            parts: None,
            joiner: Joiner::default(),
            file_line,
            giver: Giver::new(file_line, now),
            taker: Taker::new(file_line, now),
            coming: VecDeque::new(),
            files_coming: VecDeque::new(),
        }
    }

    fn is_there(&self) -> bool {
        self.shared.lock().is_connected(self.id)
    }

    fn lose(&mut self, why: Lost) {
        self.shared.with(|state| state.lose(self.id, why));
        self.taker.leave(&self.shared);
    }

    fn check(&mut self) {
        let now = self.shared.time.now();
        self.shared.with(|state| state.check(self.id, now));
        if !self.is_there() {
            self.taker.leave(&self.shared);
        }
    }

    /// What it sends now, as messages and as files.
    fn send(&mut self) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let (mut records, mut files) = (Vec::new(), Vec::new());
        if !self.is_there() {
            return (records, files);
        }
        let now = self.shared.time.now();
        while records.len() < RECORDS {
            let next = self.shared.lock().next(self.id, &mut self.parts, now);
            match next {
                Next::Record(record) | Next::Bye(record) => records.push(record),
                Next::Encode { message, report } => {
                    self.parts = Parts::new(&message, report);
                    if self.parts.is_none() {
                        self.lose(Lost::Broken);
                    }
                }
                Next::Wait(_) | Next::Gone => break,
            }
        }
        while files.len() < RECORDS
            && let Step::Send(record) = self.giver.next(&self.shared, now)
        {
            files.push(record);
        }
        (records, files)
    }

    fn receive(&mut self, now: i64) {
        let here = self.shared.time.now();
        while let Some((_, record)) = self.coming.pop_front_if(|(at, _)| *at <= now) {
            let arrived = self.joiner.take(&record);
            self.shared.with(|state| match arrived {
                Ok(arrived) => state.arrived(self.id, arrived, here),
                Err(why) => state.lose(self.id, why),
            });
        }
        while self.shared.lock().files.is_connected(self.file_line) {
            let rate = self.shared.lock().files.rate;
            if !self.taker.delay(rate, here).is_zero() {
                break;
            }
            let Some((_, record)) = self.files_coming.pop_front_if(|(at, _)| *at <= now) else { break };
            if self.taker.take(&self.shared, &record, here).is_err() {
                self.shared.with(|state| state.lose_line(self.file_line));
            }
        }
    }
}
