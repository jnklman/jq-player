//! How many connections the remote server keeps open, and for how long: a
//! program on the network must not use up the file handles the show needs,
//! and what a vanished phone leaves behind must not keep anybody out.
//!
//! [`Gate`] accepts the connections and counts them per address and in
//! total. Where one is full, the connection that matters least makes room
//! for the new one (`Link::makes_room`): one asking for nothing, one of a
//! device not let in, one whose device no longer answers. Only among
//! connections that are all in use is the new one turned away.
//!
//! [`Limited`] is an accepted connection. It ends by itself once it neither
//! asks nor takes anything for the time [`Limits`] gives it. A WebSocket's
//! life is decided by its pongs instead (`server::client`).

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, Sleep, sleep_until};

/// How many connections there may be, and how long they may do nothing.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Open connections altogether.
    pub total: usize,
    /// Open connections of one network address. A whole crew may share one
    /// (a router or proxy in between), and a browser opens up to six at once
    /// besides the page's WebSocket.
    pub per_address: usize,
    /// A connection no request comes on, or that takes nothing of its answer.
    pub idle: Duration,
    /// From a request's first byte until it is complete, and from then until
    /// its answer begins.
    pub request: Duration,
    /// A preview its player takes nothing of: longer, as a paused player
    /// lets its download stand.
    pub stalled: Duration,
    /// How often a WebSocket that says nothing is counted as silent; it is pinged every second (`PULSE` in `server.rs`)
    /// or as often as this. The browser answers by itself, also for a page that does nothing.
    pub ping: Duration,
    /// A WebSocket silent for more of these in a row than this is
    /// closed: its phone is off, asleep or out of reach.
    pub missed_pings: u32,
    /// With a ping unanswered for this long the network stood still, and what comes then may have been on its way as
    /// long: nothing is done to the show by it. The page counts the connection as lost after 5 s and says so, and a GO
    /// tapped before must not come when nobody expects it any more.
    pub late: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            // Few enough for a process that may open only 256 files (macOS).
            total: 160,
            per_address: 120,
            idle: Duration::from_secs(30),
            request: Duration::from_secs(30),
            stalled: Duration::from_secs(10 * 60),
            ping: Duration::from_secs(5),
            missed_pings: 3,
            late: Duration::from_secs(4),
        }
    }
}

/// What a connection is doing.
#[derive(Clone, Copy, Debug)]
enum Use {
    /// HTTP without a request under way (or still sending the last answer).
    Idle,
    /// A request is coming in, not complete yet.
    Asking,
    /// This many parts of the server work on the request.
    Answering(usize),
    /// A page's WebSocket; `let_in`: its device is more than a request.
    Socket { let_in: bool },
}

struct State {
    using: Use,
    /// When `using` began or the other side was last heard of, whichever is
    /// later. While a request comes in: when it began.
    since: Instant,
    /// The other side takes nothing more at the moment.
    blocked: bool,
    /// It had to make room for another connection.
    cut: bool,
    /// The task that reads and writes, woken to end it.
    task: Option<Waker>,
}

/// One connection as the server's parts see it.
pub struct Link {
    address: SocketAddr,
    limits: Limits,
    state: Mutex<State>,
}

impl Link {
    fn new(address: SocketAddr, limits: Limits) -> Self {
        let state = State { using: Use::Idle, since: Instant::now(), blocked: false, cut: false, task: None };
        Self { address, limits, state: Mutex::new(state) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A request is being answered as long as the guard lives.
    pub fn answering(self: &Arc<Self>) -> Answering {
        let mut state = self.lock();
        let parts = if let Use::Answering(parts) = state.using { parts } else { 0 };
        (state.using, state.since) = (Use::Answering(parts + 1), Instant::now());
        Answering(self.clone())
    }

    /// It is a WebSocket now, of a device that is let in or not.
    pub fn socket(&self, let_in: bool) {
        self.lock().using = Use::Socket { let_in };
        self.heard();
    }

    /// The other side showed that it is there.
    pub fn heard(&self) {
        self.lock().since = Instant::now();
    }

    /// When it has done nothing for too long; `None` while there is no limit.
    fn deadline(&self, state: &State) -> Option<Instant> {
        let limit = match state.using {
            Use::Idle => self.limits.idle,
            Use::Asking => self.limits.request,
            Use::Answering(_) if state.blocked => self.limits.stalled,
            Use::Answering(_) | Use::Socket { .. } => return None,
        };
        Some(state.since + limit)
    }

    /// How readily it makes room for another connection: the lowest first,
    /// among equals the one silent for longest. `None`: never, it is in use.
    fn makes_room(&self, now: Instant) -> Option<(u8, std::cmp::Reverse<Duration>)> {
        let state = self.lock();
        let silent = now.saturating_duration_since(state.since);
        let rank = match state.using {
            Use::Idle | Use::Asking => 0,
            Use::Socket { let_in: false } => 1,
            // Not even the last two pings were answered.
            Use::Socket { let_in: true } if silent > self.limits.ping * 2 => 2,
            Use::Answering(_) if state.blocked && silent > self.limits.ping * 2 => 3,
            Use::Socket { .. } | Use::Answering(_) => return None,
        };
        Some((rank, std::cmp::Reverse(silent)))
    }

    fn cut(&self) {
        let mut state = self.lock();
        state.cut = true;
        if let Some(task) = state.task.take() {
            task.wake();
        }
    }
}

/// See [`Link::answering`].
pub struct Answering(Arc<Link>);

impl Drop for Answering {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        if let Use::Answering(parts) = state.using {
            state.using = if parts > 1 { Use::Answering(parts - 1) } else { Use::Idle };
            state.since = Instant::now();
        }
    }
}

/// The other side of a connection, for the handlers of its requests.
#[derive(Clone)]
pub struct Peer {
    pub address: SocketAddr,
    pub link: Arc<Link>,
}

impl std::fmt::Debug for Peer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.address.fmt(f)
    }
}

impl Connected<IncomingStream<'_, Gate>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Gate>) -> Self {
        stream.remote_addr().clone()
    }
}

/// The open connections.
type Open = Arc<Mutex<Vec<Arc<Link>>>>;

fn lock(open: &Open) -> MutexGuard<'_, Vec<Arc<Link>>> {
    open.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes `link` up among the open connections, which may end another one;
/// `false` if there is no room.
fn admit(open: &Open, link: &Arc<Link>) -> bool {
    let mut open = lock(open);
    let now = Instant::now();
    let same_address = |other: &Link| other.address.ip() == link.address.ip();
    let here = open.iter().filter(|other| same_address(other)).count();
    let full = here >= link.limits.per_address;
    if full || open.len() >= link.limits.total {
        let least = open
            .iter()
            .enumerate()
            .filter(|(_, other)| !full || same_address(other))
            .filter_map(|(at, other)| Some((other.makes_room(now)?, at)))
            .min();
        let Some((_, at)) = least else { return false };
        open.remove(at).cut();
    }
    open.push(link.clone());
    true
}

/// The server's port: lets connections in as far as [`Limits`] go.
pub struct Gate {
    listener: TcpListener,
    limits: Limits,
    open: Open,
}

impl Gate {
    pub fn new(listener: TcpListener, limits: Limits) -> Self {
        Self { listener, limits, open: Open::default() }
    }
}

impl Listener for Gate {
    type Io = Limited;
    type Addr = Peer;

    async fn accept(&mut self) -> (Limited, Peer) {
        loop {
            let (stream, address) = Listener::accept(&mut self.listener).await;
            let link = Arc::new(Link::new(address, self.limits));
            if admit(&self.open, &link) {
                // Frames are small and must not wait until the device has confirmed the one before (40 ms and more).
                let _ = stream.set_nodelay(true);
                let timer = Box::pin(sleep_until(Instant::now() + self.limits.idle));
                let limited = Limited { stream, link: link.clone(), open: self.open.clone(), timer };
                return (limited, Peer { address, link });
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Peer> {
        let address = self.listener.local_addr()?;
        Ok(Peer { address, link: Arc::new(Link::new(address, self.limits)) })
    }
}

/// An accepted connection; reading and writing fail once it must end.
pub struct Limited {
    stream: TcpStream,
    link: Arc<Link>,
    open: Open,
    timer: Pin<Box<Sleep>>,
}

impl Limited {
    /// Ready with the reason if the connection must end; otherwise the task
    /// is woken when that may have changed.
    fn poll_ended(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Error> {
        loop {
            let deadline = {
                let mut state = self.link.lock();
                if state.cut {
                    return Poll::Ready(std::io::ErrorKind::ConnectionAborted.into());
                }
                if !state.task.as_ref().is_some_and(|task| task.will_wake(cx.waker())) {
                    state.task = Some(cx.waker().clone());
                }
                self.link.deadline(&state)
            };
            let Some(deadline) = deadline else { return Poll::Pending };
            if deadline <= Instant::now() {
                return Poll::Ready(std::io::ErrorKind::TimedOut.into());
            }
            if self.timer.deadline() != deadline {
                self.timer.as_mut().reset(deadline);
            }
            ready!(self.timer.as_mut().poll(cx));
        }
    }

    /// What became of writing to the other side.
    fn poll_written(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<std::io::Result<usize>>,
    ) -> Poll<std::io::Result<usize>> {
        {
            let mut state = self.link.lock();
            state.blocked = written.is_pending();
            // Taking an answer shows that the other side is there. A WebSocket's frames go into the system's buffer
            // whether or not they arrive, so only what comes from it counts.
            if written.is_ready() && matches!(state.using, Use::Idle | Use::Answering(_)) {
                state.since = Instant::now();
            }
        }
        match written {
            Poll::Pending => self.poll_ended(cx).map(Err),
            ready => ready,
        }
    }
}

impl AsyncRead for Limited {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, buf);
        if read.is_pending() {
            return self.poll_ended(cx).map(Err);
        }
        let mut state = self.link.lock();
        if buf.filled().len() > before && matches!(state.using, Use::Idle) {
            (state.using, state.since) = (Use::Asking, Instant::now());
        }
        read
    }
}

impl AsyncWrite for Limited {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.poll_written(cx, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.poll_written(cx, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        lock(&self.open).retain(|other| !Arc::ptr_eq(other, &self.link));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        total: 4,
        per_address: 2,
        idle: Duration::from_secs(30),
        request: Duration::from_secs(30),
        stalled: Duration::from_secs(600),
        ping: Duration::from_secs(5),
        missed_pings: 3,
        late: Duration::from_secs(4),
    };

    fn link(host: u8) -> Arc<Link> {
        Arc::new(Link::new(SocketAddr::from(([10, 0, 0, host], 5000)), LIMITS))
    }

    /// `link` was last heard of `secs` ago.
    fn silent(link: &Link, secs: u64) {
        let mut state = link.lock();
        state.since =
            Instant::now().checked_sub(Duration::from_secs(secs)).expect("the clock runs that long");
    }

    fn is_cut(link: &Link) -> bool {
        link.lock().cut
    }

    #[test]
    fn the_connection_that_matters_least_makes_room() {
        // Each makes room before the ones after it, however long those are silent.
        let idle = link(1);
        let waiting = link(1);
        waiting.socket(false);
        let gone = link(1);
        gone.socket(true);
        silent(&gone, 60);
        let order = [&idle, &waiting, &gone];
        for (at, first) in order.iter().enumerate() {
            for later in &order[at + 1..] {
                let open = Open::new(Mutex::new(vec![(*later).clone(), (*first).clone()]));
                assert!(admit(&open, &link(1)));
                assert!(is_cut(first) && !is_cut(later));
                first.lock().cut = false;
            }
        }
        let open = Open::new(Mutex::new(vec![link(1), link(1)]));
        let older = lock(&open)[1].clone();
        silent(&older, 3);
        assert!(admit(&open, &link(1)));
        assert!(is_cut(&older), "among equals the one silent for longest");
    }

    #[test]
    fn a_device_that_answers_is_never_put_out() {
        let sockets = [link(1), link(1)];
        sockets.iter().for_each(|s| s.socket(true));
        let open = Open::new(Mutex::new(sockets.to_vec()));
        assert!(!admit(&open, &link(1)), "its address is full");
        assert!(admit(&open, &link(2)), "another address is not");
        assert!(sockets.iter().all(|s| !is_cut(s)));
        // The same phone again, its old connection still there but dead.
        silent(&sockets[0], 11);
        assert!(admit(&open, &link(1)));
        assert!(is_cut(&sockets[0]) && !is_cut(&sockets[1]));
    }

    #[test]
    fn all_addresses_together_have_a_limit() {
        let open = Open::default();
        let links: Vec<_> = (1..=5).map(link).collect();
        assert!(links[..4].iter().all(|l| admit(&open, l)));
        let answering = links[0].answering();
        silent(&links[0], 60);
        silent(&links[2], 20);
        assert!(admit(&open, &links[4]));
        assert!(is_cut(&links[2]) && !is_cut(&links[0]), "one whose request is being answered stays");
        assert_eq!(lock(&open).len(), LIMITS.total);
        drop(answering);
        assert!(admit(&open, &link(9)));
    }

    #[test]
    fn each_use_has_its_own_time() {
        let link = link(1);
        let left = |link: &Link| {
            let state = link.lock();
            link.deadline(&state).map(|deadline| deadline - state.since)
        };
        assert_eq!(left(&link), Some(LIMITS.idle));
        let answering = link.answering();
        assert_eq!(left(&link), None, "the server is working");
        link.lock().blocked = true;
        assert_eq!(left(&link), Some(LIMITS.stalled));
        let body = link.answering();
        drop(answering);
        assert_eq!(left(&link), Some(LIMITS.stalled), "the answer's body is still being sent");
        drop(body);
        assert_eq!(left(&link), Some(LIMITS.idle));
        link.socket(true);
        assert_eq!(left(&link), None, "its pongs decide");
    }
}
