//! What the owner has of a link.

use std::io;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::clock::{ClockEstimate, Stamp};
use crate::error::Lost;
use crate::key::{Code, typed_code};
use crate::net::{self, Listening, Sockets, Target, spawn};
use crate::shared::{Shared, Time};
use crate::state::State;
use crate::{Config, Event, Fetch, FileId, Key, Payload, Peer, PeerBeat, WantedId};

/// One side of the connection between two machines. No call waits for the network or a disk. Dropping it says goodbye
/// to the peer, without waiting for that either.
pub struct Link<M, B> {
    shared: Arc<Shared<M, B>>,
    sockets: Option<Sockets>,
    port: Option<u16>,
}

/// Opens links: over the network ([`Tcp`]), or simulated in tests.
pub trait Opener<M, B>: Send {
    fn listen(&self, at: SocketAddr, config: Config<B>) -> io::Result<Link<M, B>>;
    fn connect(&self, host: &str, port: u16, config: Config<B>) -> io::Result<Link<M, B>>;
}

pub struct Tcp;

impl<M: Payload, B: Payload + Clone> Opener<M, B> for Tcp {
    fn listen(&self, at: SocketAddr, config: Config<B>) -> io::Result<Link<M, B>> {
        Link::listen(at, config)
    }

    fn connect(&self, host: &str, port: u16, config: Config<B>) -> io::Result<Link<M, B>> {
        Link::connect(host, port, config)
    }
}

impl<M: Payload, B: Payload + Clone> Link<M, B> {
    fn new(config: Config<B>) -> Self {
        let time = Time::Real { epoch: Instant::now() };
        let wake = config.wake.clone();
        let state = State::new(config, time.now());
        Self { shared: Shared::new(state, time, wake), sockets: None, port: None }
    }

    /// Lets the peer connect to `at`, and is found there by a [`crate::Search`] if the same UDP port is free.
    pub fn listen(at: SocketAddr, config: Config<B>) -> io::Result<Self> {
        let tcp = TcpListener::bind(at)?;
        tcp.set_nonblocking(true)?;
        let port = tcp.local_addr()?.port();
        let search = UdpSocket::bind((at.ip(), port)).ok();
        let search = search.filter(|socket| socket.set_nonblocking(true).is_ok());
        let sockets = Arc::new(Mutex::new(Some(Listening { tcp, search })));
        let mut link = Self::new(config);
        let (shared, listening) = (link.shared.clone(), sockets.clone());
        spawn("jq-link-listen", move || net::listen(&shared, &listening))?;
        link.sockets = Some(sockets);
        link.port = Some(port);
        Ok(link)
    }

    /// Connects to the listening side at `host`, a name or an address, again and again until it is there, once there is
    /// a key.
    pub fn connect(host: &str, port: u16, config: Config<B>) -> io::Result<Self> {
        let link = Self::new(config);
        let (shared, target) = (link.shared.clone(), Target { host: host.to_owned(), port });
        spawn("jq-link-connect", move || net::connect(&shared, &target))?;
        Ok(link)
    }
}

impl<M, B: Clone + serde::Serialize> Link<M, B> {
    #[cfg(any(test, feature = "sim"))]
    pub(crate) fn simulated(shared: Arc<Shared<M, B>>) -> Self {
        Self { shared, sockets: None, port: None }
    }

    /// The state sent with every heartbeat from now on. Between two calls the link goes on sending the last one, along
    /// with how long its owner has not polled it.
    pub fn set_beat(&self, beat: B) {
        // (Nobody has to wake up for it.)
        self.shared.lock().set_beat(beat);
    }
}

impl<M, B> Link<M, B> {
    /// Where it listens.
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// What has happened since the last time, in order. To be called all the time: the peer sees how long it was not.
    pub fn poll(&self) -> Vec<Event<M>> {
        let now = self.shared.time.now();
        self.shared.lock().poll(now)
    }

    /// Sends a message, after all sent before. Whether it is on its way: not without a connection. A peer that does not
    /// take what is sent fast enough loses the connection, and never holds up this side. A message of more than 64 MiB
    /// ends it as well.
    pub fn send(&self, message: M) -> bool {
        self.put(message, false)
    }

    /// Sends a message of which only the latest counts: one from before that is not on its way yet is left out, as is
    /// one the peer's owner has not polled yet.
    pub fn report(&self, message: M) -> bool {
        self.put(message, true)
    }

    fn put(&self, message: M, report: bool) -> bool {
        let now = self.shared.time.now();
        self.shared.with(|state| state.send(message, report, now))
    }

    /// How many messages are still to be sent. Whoever has something large that may soon be out of date, like a show
    /// being edited, holds the next until this is 0.
    pub fn backlog(&self) -> usize {
        self.shared.lock().backlog()
    }

    /// Of the hello of the connections from now on; a peer that is there has to be told by a message.
    pub fn set_term(&self, term: u64) {
        self.shared.lock().hello.term = term;
    }

    /// Who is connected.
    pub fn peer(&self) -> Option<Peer> {
        self.shared.lock().connection.as_ref().map(|connection| connection.peer.clone())
    }

    /// The peer's last heartbeat.
    pub fn peer_beat(&self) -> Option<PeerBeat<B>>
    where
        B: Clone,
    {
        let beat = self.shared.lock().connection.as_ref()?.beat.clone()?;
        Some(PeerBeat { value: beat.value, idle: beat.idle, at: self.shared.time.instant(beat.at)? })
    }

    /// How long nothing was heard of the peer, if one is connected.
    pub fn silent_for(&self) -> Option<Duration> {
        let now = self.shared.time.now();
        self.shared.lock().connection.as_ref().map(|connection| now.since(connection.heard))
    }

    /// How the peer's clock differs from this one's, and how far away it is; soon after it has connected.
    pub fn clock(&self) -> Option<ClockEstimate> {
        let now = self.shared.time.now();
        self.shared.lock().connection.as_ref()?.clock.estimate(now)
    }

    /// A time to be sent to the peer, who makes it one of its own with [`Self::instant`].
    pub fn stamp(&self, at: Instant) -> Stamp {
        self.shared.time.stamp(at)
    }

    /// When the peer's `stamp` was, by this machine's clock.
    pub fn instant(&self, stamp: Stamp) -> Option<Instant> {
        let offset = self.clock()?.offset;
        self.shared.time.instant(Stamp(stamp.0.checked_sub(offset)?))
    }

    /// On the listening side: a new code to be shown, with which one machine can pair. It is void once that is done,
    /// after a few wrong ones ([`crate::PairingError::WrongCode`]) or with [`Self::stop_pairing`].
    pub fn start_pairing(&self) -> String {
        let code = Code::random();
        let digits = code.digits.clone();
        self.shared.lock().code = Some(code);
        digits
    }

    pub fn stop_pairing(&self) {
        self.shared.lock().code = None;
    }

    /// Whether the code of [`Self::start_pairing`] is still good.
    pub fn is_pairing(&self) -> bool {
        self.shared.lock().code.is_some()
    }

    /// On the connecting side: pairs by the code the other side shows, in place of any key there is. Tried once; what
    /// came of it is told as [`Event::Paired`] or [`Event::PairingFailed`].
    pub fn pair(&self, code: &str) {
        self.shared.with(|state| {
            state.disconnect(Lost::Replaced);
            state.pair_with = Some(typed_code(code));
        });
    }

    /// Another key, or none: whoever is connected with the one before is not any more.
    pub fn set_key(&self, key: Option<Key>) {
        self.shared.with(|state| {
            if state.key != key {
                state.disconnect(Lost::Replaced);
                state.key = key;
            }
        });
    }

    /// Gets a file from the peer: after those asked for before, and as soon as there is a connection. It goes on by
    /// itself after a lost one, until it is done, fails or is cancelled.
    pub fn fetch(&self, fetch: Fetch) -> FileId {
        self.shared.with(|state| state.files.fetch(fetch))
    }

    /// Nothing more is told of the file. What has come of it stays at [`Fetch::to`]; it may still be written to for a
    /// moment, so ask for another file at another path.
    pub fn cancel(&self, id: FileId) {
        self.shared.with(|state| state.cancel_fetch(id));
    }

    /// Answers [`Event::FileWanted`] with the file to be read, or `None` if the peer does not get it.
    pub fn serve(&self, id: WantedId, path: Option<PathBuf>) {
        self.shared.with(|state| state.files.serve(id, path));
    }

    /// How many bytes per second are read and sent, and received and written, at most: [`crate::UNLIMITED`], or as
    /// little as 0, which halts files until it is raised. It takes effect at once.
    pub fn set_file_rate(&self, rate: u64) {
        if self.shared.lock().files.rate != rate {
            self.shared.with(|state| state.files.rate = rate);
        }
    }

    /// Closes it as dropping does, but waits up to `within` for the peer to have heard all that was sent and the goodbye;
    /// for the end of the program, which would cut the link's threads off.
    pub fn finish(self, within: Duration) {
        self.close();
        let deadline = Instant::now() + within;
        let mut state = self.shared.lock();
        while state.connection.is_some() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else { return };
            state = Shared::wait(&self.shared.work, state, left);
        }
    }

    fn close(&self) {
        if let Some(sockets) = &self.sockets {
            // The port is free again at once.
            sockets.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
        let now = self.shared.time.now();
        self.shared.with(|state| {
            state.closed.get_or_insert(now);
            state.code = None;
            state.files.disconnected();
        });
    }
}

#[cfg(test)]
impl<M, B> Link<M, B> {
    pub(crate) fn shared(&self) -> &Shared<M, B> {
        &self.shared
    }

    pub(crate) fn shared_key(&self) -> Option<Key> {
        self.shared.lock().key.clone()
    }

    pub(crate) fn is_searchable(&self) -> bool {
        let sockets = self.sockets.as_ref().map(|sockets| sockets.lock().unwrap());
        sockets.is_some_and(|sockets| sockets.as_ref().is_some_and(|sockets| sockets.search.is_some()))
    }
}

impl<M, B> Drop for Link<M, B> {
    fn drop(&mut self) {
        self.close();
    }
}
