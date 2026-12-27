//! The state of a link and what changes it, without sockets, threads or a clock of its own: the threads of `net.rs`
//! and the simulated link both drive it.

use std::collections::VecDeque;
use std::time::Duration;

use crate::clock::{Clock, Stamp};
use crate::error::{Lost, PairingError, Refusal};
use crate::files::Files;
use crate::key::Code;
use crate::record::{self, Arrived, Beat, Parts};
use crate::{BEAT_EVERY, Config, Event, Hello, Key, Peer, SILENCE};

/// Messages waiting to be sent, and how long the first may wait. Whoever falls behind further is cut off, as what
/// comes so late is worth nothing and has to be made good otherwise.
const MAX_QUEUE: usize = 1024;
const MAX_WAIT: Duration = Duration::from_secs(5);
/// What may wait for the owner.
const MAX_INBOX: usize = 4096;
const MAX_INBOX_BYTES: usize = 2 * record::MAX_MESSAGE;
/// The first heartbeats come faster, so that the clocks are soon compared.
const FIRST_BEATS: u32 = 10;
const FIRST_BEAT_EVERY: Duration = Duration::from_millis(20);
/// The same refusal of unknown others is told this often at most.
const REFUSALS_EVERY: Duration = Duration::from_secs(10);
/// How long a closed link goes on, to send what is left and say goodbye.
pub(crate) const FAREWELL: Duration = Duration::from_secs(1);

/// An event waiting for the owner.
struct Entry<M> {
    event: Event<M>,
    kind: Kind,
    bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    /// A later one takes its place.
    Report,
}

struct Queued<M> {
    message: M,
    report: bool,
    since: Stamp,
}

/// As [`crate::PeerBeat`], by this side's clock.
#[derive(Clone)]
pub(crate) struct HeardBeat<B> {
    pub value: B,
    pub idle: Duration,
    pub at: Stamp,
}

pub(crate) struct Connection<M, B> {
    pub id: u64,
    pub peer: Peer,
    /// Told the peer in the welcome; the connection for files names it.
    pub session: [u8; 16],
    queue: VecDeque<Queued<M>>,
    pub heard: Stamp,
    pub beat: Option<HeardBeat<B>>,
    /// The peer's last heartbeat: when it was sent and when it came.
    echo: Option<(Stamp, Stamp)>,
    next_beat: Stamp,
    beats: u32,
    pub clock: Clock,
    /// Ends the connection beneath, from any thread and at once.
    closer: Box<dyn Fn() + Send>,
    said_bye: bool,
}

/// What the sending thread has to do next.
pub(crate) enum Next<M> {
    Record(Vec<u8>),
    /// To be made into [`Parts`], then asked again.
    Encode {
        message: M,
        report: bool,
    },
    /// Nothing for this long, unless something comes.
    Wait(Duration),
    /// The goodbye, after which there is nothing more.
    Bye(Vec<u8>),
    /// The connection is over.
    Gone,
}

pub(crate) struct State<M, B> {
    pub version: String,
    pub hello: Hello,
    pub key: Option<Key>,
    /// The code shown, on the listening side.
    pub code: Option<Code>,
    /// The code to pair with next, on the connecting side.
    pub pair_with: Option<String>,
    beat: B,
    polled: Stamp,
    inbox: VecDeque<Entry<M>>,
    inbox_bytes: usize,
    told: u64,
    pub connection: Option<Connection<M, B>>,
    next_id: u64,
    refused: Vec<(Refusal, Stamp)>,
    pub files: Files,
    /// Since when the owner has let go of it.
    pub closed: Option<Stamp>,
}

impl<M, B: Clone + serde::Serialize> State<M, B> {
    pub fn new(config: Config<B>, now: Stamp) -> Self {
        Self {
            version: config.version,
            hello: config.hello,
            key: config.key,
            code: None,
            pair_with: None,
            beat: config.beat,
            polled: now,
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            told: 0,
            connection: None,
            next_id: 0,
            refused: Vec::new(),
            files: Files::default(),
            closed: None,
        }
    }

    pub fn set_beat(&mut self, beat: B) {
        self.beat = beat;
    }

    /// The next thing for the sending side of connection `id`, of which `parts` is the message being sent.
    pub fn next(&mut self, id: u64, parts: &mut Option<Parts>, now: Stamp) -> Next<M> {
        let idle = now.since(self.polled);
        let closed = self.closed;
        let value = &self.beat;
        let Some(connection) = self.connection.as_mut().filter(|connection| connection.id == id) else {
            return Next::Gone;
        };
        if connection.said_bye {
            return Next::Gone;
        }
        if now >= connection.next_beat {
            let every = if connection.beats < FIRST_BEATS { FIRST_BEAT_EVERY } else { BEAT_EVERY };
            connection.beats = connection.beats.saturating_add(1);
            connection.next_beat = now.after(every);
            let idle = idle.as_micros() as u64;
            let beat = Beat { sent: now, heard: connection.echo, idle, value: value.clone() };
            if let Some(record) = record::beat(&beat) {
                return Next::Record(record);
            }
        }
        if let Some(sending) = parts {
            let (record, last) = sending.next();
            if last {
                *parts = None;
            }
            return Next::Record(record);
        }
        let late = closed.is_some_and(|since| now.since(since) > FAREWELL);
        match connection.queue.pop_front() {
            Some(queued) if !late => Next::Encode { message: queued.message, report: queued.report },
            _ if closed.is_some() => {
                connection.said_bye = true;
                Next::Bye(record::bye())
            }
            _ => Next::Wait(connection.next_beat.since(now)),
        }
    }
}

impl<M, B> State<M, B> {
    /// Counts what was put into the inbox.
    pub fn told(&self) -> u64 {
        self.told
    }

    pub fn tell(&mut self, event: Event<M>) {
        self.push(event, Kind::Plain, 0);
    }

    fn push(&mut self, event: Event<M>, kind: Kind, bytes: usize) {
        if self.closed.is_some() {
            return;
        }
        self.told += 1;
        self.inbox_bytes += bytes;
        self.inbox.push_back(Entry { event, kind, bytes });
    }

    /// Takes back events not polled yet.
    pub fn untell(&mut self, mut gone: impl FnMut(&Event<M>) -> bool) {
        self.inbox.retain(|entry| entry.kind != Kind::Plain || !gone(&entry.event));
    }

    pub fn poll(&mut self, now: Stamp) -> Vec<Event<M>> {
        self.polled = now;
        self.inbox_bytes = 0;
        self.inbox.drain(..).map(|entry| entry.event).collect()
    }

    /// Whether it is on its way. Nothing is without a connection; a peer that falls behind loses its.
    pub fn send(&mut self, message: M, report: bool, now: Stamp) -> bool {
        let Some(connection) = &mut self.connection else { return false };
        if report {
            connection.queue.retain(|queued| !queued.report);
        }
        let waited = connection.queue.front().map_or(Duration::ZERO, |first| now.since(first.since));
        if connection.queue.len() >= MAX_QUEUE || waited > MAX_WAIT {
            let id = connection.id;
            self.lose(id, Lost::TooSlow);
            return false;
        }
        connection.queue.push_back(Queued { message, report, since: now });
        true
    }

    pub fn backlog(&self) -> usize {
        self.connection.as_ref().map_or(0, |connection| connection.queue.len())
    }

    /// Takes a peer that has shown it has the key. The same machine takes the place of its former connection, which
    /// may have died without anybody noticing yet; any other has to wait until there is none.
    pub fn connect(
        &mut self,
        peer: Peer,
        session: [u8; 16],
        closer: Box<dyn Fn() + Send>,
        now: Stamp,
    ) -> Result<u64, Refusal> {
        if peer.hello.machine == self.hello.machine {
            return Err(Refusal::SameMachine);
        }
        if self.closed.is_some() {
            return Err(Refusal::Busy);
        }
        if let Some(connection) = &self.connection {
            if connection.peer.hello.machine != peer.hello.machine {
                return Err(Refusal::Busy);
            }
            let id = connection.id;
            self.lose(id, Lost::Replaced);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.connection = Some(Connection {
            id,
            peer: peer.clone(),
            session,
            queue: VecDeque::new(),
            heard: now,
            beat: None,
            echo: None,
            next_beat: now,
            beats: 0,
            clock: Clock::default(),
            closer,
            said_bye: false,
        });
        self.refused.clear();
        self.tell(Event::Connected(peer));
        Ok(id)
    }

    pub fn is_connected(&self, id: u64) -> bool {
        self.connection.as_ref().is_some_and(|connection| connection.id == id)
    }

    /// Ends connection `id`, if it is still there.
    pub fn lose(&mut self, id: u64, why: Lost) {
        if let Some(connection) = self.connection.take_if(|connection| connection.id == id) {
            (connection.closer)();
            self.files.disconnected();
            self.untell(|event| matches!(event, Event::FileWanted { .. }));
            self.tell(Event::Lost(why));
        }
    }

    /// Ends whatever connection there is.
    pub fn disconnect(&mut self, why: Lost) {
        if let Some(id) = self.connection.as_ref().map(|connection| connection.id) {
            self.lose(id, why);
        }
    }

    /// Something has come in on connection `id`.
    pub fn arrived(&mut self, id: u64, arrived: Arrived<M, B>, now: Stamp) {
        let Some(connection) = self.connection.as_mut().filter(|connection| connection.id == id) else {
            return;
        };
        connection.heard = now;
        match arrived {
            Arrived::Part => {}
            Arrived::Beat(beat) => {
                if let Some((sent, received)) = beat.heard {
                    connection.clock.add(sent, received, beat.sent, now);
                }
                connection.echo = Some((beat.sent, now));
                connection.beat =
                    Some(HeardBeat { value: beat.value, idle: Duration::from_micros(beat.idle), at: now });
            }
            Arrived::Message { message, report, bytes } => {
                if report {
                    let bytes = &mut self.inbox_bytes;
                    self.inbox.retain(|entry| {
                        let stays = entry.kind != Kind::Report;
                        *bytes -= if stays { 0 } else { entry.bytes };
                        stays
                    });
                }
                if self.inbox.len() >= MAX_INBOX || self.inbox_bytes + bytes > MAX_INBOX_BYTES {
                    self.lose(id, Lost::Overrun);
                    return;
                }
                self.push(Event::Message(message), if report { Kind::Report } else { Kind::Plain }, bytes);
            }
            Arrived::Bye => self.lose(id, Lost::Left),
        }
    }

    /// Ends connection `id` if nothing was heard for too long, or if its farewell is over.
    pub fn check(&mut self, id: u64, now: Stamp) {
        let Some(connection) = self.connection.as_ref().filter(|connection| connection.id == id) else {
            return;
        };
        if now.since(connection.heard) > SILENCE {
            self.lose(id, Lost::Silent);
        } else if self.closed.is_some_and(|since| now.since(since) > 2 * FAREWELL) {
            self.lose(id, Lost::Left);
        }
    }

    /// Somebody from `from` was turned away. Told now and then only, as anybody can bring this about.
    pub fn turned_away(&mut self, from: String, why: Refusal, now: Stamp) {
        self.refused.retain(|(_, at)| now.since(*at) < REFUSALS_EVERY);
        // Any number of versions can be made up.
        let same = |known: &Refusal| {
            known == &why || matches!((known, &why), (Refusal::Version { .. }, Refusal::Version { .. }))
        };
        if !self.refused.iter().any(|(known, _)| same(known)) {
            self.refused.push((why.clone(), now));
            self.tell(Event::Refused { from: Some(from), why });
        }
    }

    /// Somebody has tried a code: whether it was the one shown, which is then used up. `right` says if it fitted
    /// `digits`, the code that was shown when the attempt began.
    pub fn code_tried(&mut self, digits: &str, right: bool) -> Result<(), PairingError> {
        let Some(code) = self.code.as_mut().filter(|code| code.digits == digits) else {
            return Err(PairingError::NotOpen);
        };
        if right {
            self.code = None;
            return Ok(());
        }
        code.left = code.left.saturating_sub(1);
        let error = PairingError::WrongCode { left: code.left };
        if code.left == 0 {
            self.code = None;
        }
        self.tell(Event::PairingFailed(error.clone()));
        Err(error)
    }

    /// Both have the new key; whoever was connected with the one before is not any more.
    pub fn paired(&mut self, key: Key, peer: Peer) {
        self.disconnect(Lost::Replaced);
        self.key = Some(key.clone());
        self.refused.clear();
        self.tell(Event::Paired { key, peer });
    }
}
