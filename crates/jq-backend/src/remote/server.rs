//! The remote server: the remote page (the built `remote/` web project), a
//! join request over HTTP, a WebSocket per open page and the devices'
//! previews (`/media/…`, see `render.rs`). It runs on a thread with a runtime
//! of its own, apart from the UI and the show thread, which it only reaches
//! through the request queue; whatever goes wrong in here ends at most the
//! server. How many connections it keeps and for how long: `connections.rs`.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Request as HttpRequest, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use jq_core::Control;
use jq_core::error::{AppError, Error};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use super::clients::{Lookup, Registry};
use super::connections::{Gate, Limits, Peer};
use super::holds::Holds;
use super::hub::{Frame, Hub, Receivers, ShowFrame};
use super::protocol::{self, Call, ClientMessage, Role};
use super::render::{Previews, Progress};
use super::view;
use crate::backend::Request;
use crate::channel::{Backend, REPLY_TIMEOUT};
use crate::language::{self, LanguageInfo};
use crate::random::random_hex;

/// Name of the cookie holding a device's token.
const COOKIE: &str = "jq_remote";
/// A year: the device stays known until the host removes it.
const COOKIE_AGE: u64 = 365 * 24 * 60 * 60;
/// Sent after this long without any other frame (every frame tells the page
/// the connection lives); the page counts it as lost after 5 s without one.
const PING_INTERVAL: Duration = Duration::from_secs(2);
/// A client that takes longer than this for one frame is cut off.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest message taken from a client, bytes: its longest call, keys of its
/// own, is far shorter. A longer one ends the connection.
const MAX_MESSAGE: usize = 64 * 1024;
/// Calls of a connection the show thread or the disk may be answering at
/// once; more are refused, so a page that asks faster than it is answered
/// piles up nothing, and a GO never waits behind them.
const MAX_WAITING: usize = 4;
/// How often a device is pinged: often enough to know how long its network stood still ([`Limits::late`]).
const PULSE: Duration = Duration::from_secs(1);
/// Close code telling the page it was removed (not to reconnect).
const CLOSE_REMOVED: u16 = 4001;
/// How long stopping waits for the server's thread to end.
const STOP_WAIT: Duration = Duration::from_secs(1);
/// How often previews nobody asks for any more are dropped.
const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
/// Bytes of a preview sent at a time.
const MEDIA_CHUNK: usize = 64 * 1024;
/// Event telling a device how far its preview is rendered (`render::Report`).
const PREVIEW_PROGRESS: &str = "preview_progress";

/// A file of the remote page.
pub struct Asset {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// Looks up a file of the remote page by its path (`index.html`, `assets/…`).
pub type Assets = Arc<dyn Fn(&str) -> Option<Asset> + Send + Sync>;

/// Port of the Vite dev server (`remote/vite.config.js`), which has the current page in a
/// development build.
pub const DEV_SERVER_PORT: u16 = 1420;

/// GET `path` from the Vite dev server, as plain HTTP/1.0; `None` if it does
/// not run or has no such file. For development builds only.
pub fn dev_server_asset(path: &str) -> Option<Asset> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", DEV_SERVER_PORT)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    write!(stream, "GET /{path} HTTP/1.0\r\nHost: localhost:{DEV_SERVER_PORT}\r\n\r\n").ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let split = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&response[..split]);
    if !head.lines().next()?.contains(" 200") {
        return None;
    }
    let mime = head
        .lines()
        .find_map(|line| line.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-type")))
        .map_or("application/octet-stream".to_owned(), |(_, v)| v.trim().to_owned());
    Some(Asset { bytes: response[split + 4..].to_vec(), mime })
}

/// What every connection needs.
pub struct Shared {
    pub backend: Backend,
    pub hub: Hub,
    pub registry: Registry,
    pub assets: Assets,
    /// Random per program start: a page that reconnects to a new one knows
    /// the host restarted (its view revisions start again).
    pub instance: String,
    /// The language setting and what it resolves to (`get_language`).
    pub language: Arc<dyn Fn() -> LanguageInfo + Send + Sync>,
    /// The devices' previews, rendered on a thread of their own (also held
    /// by the app, which clears them when it ends).
    pub previews: Arc<Previews>,
    pub limits: Limits,
}

impl Shared {
    pub fn new(
        backend: Backend,
        hub: Hub,
        registry: Registry,
        assets: Assets,
        previews: Arc<Previews>,
    ) -> Self {
        Self {
            backend,
            hub,
            registry,
            assets,
            instance: random_hex(8),
            language: Arc::new(language::current),
            previews,
            limits: Limits::default(),
        }
    }
}

/// A running server; dropping it stops it.
pub struct Server {
    port: u16,
    stop: Option<oneshot::Sender<()>>,
    done: std_mpsc::Receiver<()>,
}

impl Server {
    /// Listens on `port` of every interface (0: any free port). `failed` is
    /// told if the server breaks down later.
    pub fn start(
        port: u16,
        shared: Arc<Shared>,
        failed: impl FnOnce(Error) + Send + 'static,
    ) -> Result<Self, Error> {
        let system = |e: std::io::Error| Error::from(e.to_string());
        let listener = std::net::TcpListener::bind(("0.0.0.0", port)).map_err(system)?;
        listener.set_nonblocking(true).map_err(system)?;
        let port = listener.local_addr().map_err(system)?.port();
        let (stop, stopped) = oneshot::channel();
        let (finished, done) = std_mpsc::channel();
        std::thread::Builder::new()
            .name("jq-remote".into())
            .spawn(move || {
                let run = catch_unwind(AssertUnwindSafe(|| serve(listener, shared, stopped)));
                match run {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => failed(e.into()),
                    Err(_) => failed(AppError::RemoteCrashed.into()),
                }
                let _ = finished.send(());
            })
            .map_err(system)?;
        Ok(Self { port, stop: Some(stop), done })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        // So the port is free again for a server started right after.
        let _ = self.done.recv_timeout(STOP_WAIT);
    }
}

fn serve(
    listener: std::net::TcpListener,
    shared: Arc<Shared>,
    stopped: oneshot::Receiver<()>,
) -> Result<(), String> {
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let served = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
        let sweeping = shared.clone();
        tokio::spawn(async move {
            let mut sweep = tokio::time::interval(SWEEP_INTERVAL);
            loop {
                sweep.tick().await;
                let registry = &sweeping.registry;
                sweeping.previews.sweep(|client| registry.may_preview(client));
            }
        });
        let gate = Gate::new(listener, shared.limits);
        let app = router(shared).into_make_service_with_connect_info::<Peer>();
        tokio::select! {
            served = axum::serve(gate, app) => served.map_err(|e| e.to_string()),
            _ = stopped => Ok(()),
        }
    });
    // Ends the connections still open. Without waiting for calls under way:
    // they may wait for the show thread, which waits for this one to end.
    runtime.shutdown_background();
    served
}

fn router(shared: Arc<Shared>) -> Router {
    let limit = shared.limits.request;
    Router::new()
        .route("/", get(page))
        .route("/api/me", get(me))
        .route("/api/join", post(join))
        .route("/ws", get(socket))
        .route("/media/{file}", get(media))
        .fallback(get(asset))
        .layer(from_fn(move |ConnectInfo(peer): ConnectInfo<Peer>, request: HttpRequest, next: Next| {
            answer(peer, request, next, limit)
        }))
        .with_state(shared)
}

/// Has a request answered, within `limit` (its body may come slowly or not
/// at all).
async fn answer(peer: Peer, request: HttpRequest, next: Next, limit: Duration) -> Response {
    let _answering = peer.link.answering();
    match tokio::time::timeout(limit, next.run(request)).await {
        Ok(response) => response,
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

/// The page itself; whoever opens it is asked for a name first.
async fn page(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    file(&shared, "index.html", &headers).await
}

async fn asset(State(shared): State<Arc<Shared>>, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    // Only the page's built files. A development build takes them from the
    // Vite dev server, which serves the sources under their own paths
    // (`src/…`, `@vite/client`, `node_modules/…`) and needs the query
    // (`?v=…`, `?import`).
    let dev = cfg!(debug_assertions);
    let allowed = dev || path.starts_with("assets/") || REMOTE_ROOT_FILES.contains(&path);
    if !allowed || path.contains("..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let request = match uri.path_and_query() {
        Some(full) if dev => full.as_str().trim_start_matches('/'),
        _ => path,
    };
    file(&shared, request, &headers).await
}

/// Files outside `assets/` the remote page uses.
const REMOTE_ROOT_FILES: &[&str] = &["remote.webmanifest", "favicon.svg"];

async fn file(shared: &Arc<Shared>, path: &str, headers: &HeaderMap) -> Response {
    let assets = shared.assets.clone();
    let owned = path.to_owned();
    let Ok(Some(found)) = tokio::task::spawn_blocking(move || assets(&owned)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut response = (StatusCode::OK, found.bytes).into_response();
    let set = response.headers_mut();
    if let Ok(mime) = HeaderValue::from_str(&found.mime) {
        set.insert(header::CONTENT_TYPE, mime);
    }
    // Built files carry a hash in their name; the page itself must be fresh
    // after an update.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    set.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    set.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if path.ends_with(".html") && !cfg!(debug_assertions) {
        let host = host(headers).unwrap_or_default();
        let csp = format!(
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             media-src 'self'; connect-src 'self' ws://{host}; frame-ancestors 'none'"
        );
        if let Ok(csp) = HeaderValue::from_str(&csp) {
            set.insert(header::CONTENT_SECURITY_POLICY, csp);
        }
    }
    response
}

/// The device the cookie names: `{id, name, role}`, or `null` if it has to
/// ask to join (first visit, removed, or the host's address changed).
async fn me(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    let found = token(&headers).and_then(|token| shared.registry.lookup(&token));
    axum::Json(found.map(|found| identity(&found))).into_response()
}

#[derive(Deserialize)]
struct JoinRequest {
    name: String,
}

/// A new request to join; sets the cookie with the device's token.
async fn join(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    headers: HeaderMap,
    axum::Json(request): axum::Json<JoinRequest>,
) -> Response {
    if !same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match shared.registry.join(&request.name, Some(peer.address.to_string())) {
        Ok((token, found)) => {
            let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={COOKIE_AGE}");
            let mut response = axum::Json(identity(&found)).into_response();
            if let Ok(cookie) = HeaderValue::from_str(&cookie) {
                response.headers_mut().insert(header::SET_COOKIE, cookie);
            }
            response
        }
        Err(e) => (StatusCode::TOO_MANY_REQUESTS, axum::Json(e)).into_response(),
    }
}

fn identity(found: &Lookup) -> serde_json::Value {
    serde_json::json!({ "id": found.id, "name": found.name, "role": found.role.borrow().unwrap_or(Role::Pending) })
}

async fn socket(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    // A page from elsewhere must not use the device's cookie to connect
    // (SameSite is not kept by every browser for WebSockets).
    if !same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(found) = token(&headers).and_then(|token| shared.registry.lookup(&token)) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    upgrade
        .max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| client(socket, shared, found, peer))
}

/// One open page: sends what its role lets it see and runs its calls.
async fn client(mut socket: WebSocket, shared: Arc<Shared>, found: Lookup, peer: Peer) {
    let _open = shared.registry.connect(&found.id, peer.address.to_string());
    let (id, mut roles, mut options) = (found.id, found.role, found.options);
    let Some(mut role) = *roles.borrow_and_update() else { return };
    peer.link.socket(role != Role::Pending);
    let mut feeds = shared.hub.subscribe();
    let mut previews = shared.previews.follow(&id);
    // Replies that come later, and how many are still to come.
    let (replies, mut replied) = mpsc::unbounded_channel::<String>();
    let mut waiting = 0;
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_INTERVAL, PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Asks whether the device is still there, whatever else is sent, and how many of these it left unanswered.
    let limits = shared.limits;
    let mut probe = tokio::time::interval_at(tokio::time::Instant::now() + limits.ping, limits.ping);
    probe.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut missed = 0;
    let mut pulse = Pulse::default();
    let mut beat = tokio::time::interval(PULSE.min(limits.ping));
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // However this ends, the buttons the page holds down are let go.
    let holds = Holds::new(shared.backend.clone());

    let hello = protocol::hello(&shared.instance, &id, &found.name, role, &options.borrow_and_update());
    if !send(&mut socket, hello).await {
        return;
    }
    if role != Role::Pending && !send_latest(&mut socket, role, &mut feeds).await {
        return;
    }
    loop {
        let frame: Option<String> = tokio::select! {
            message = socket.recv() => {
                missed = 0;
                peer.link.heard();
                holds.heard();
                match message {
                    Some(Ok(Message::Text(text))) => {
                        // The role as it is now: a change may not have been taken below yet.
                        let now = (*roles.borrow()).unwrap_or(Role::Pending);
                        let takes = Takes { actions: !pulse.stood_still(limits.late), questions: waiting < MAX_WAITING };
                        match call(&shared, &id, now, &text, &holds, &replies, takes) {
                            Answer::Now(reply) => Some(reply),
                            Answer::Later => {
                                waiting += 1;
                                None
                            }
                            Answer::None => None,
                        }
                    }
                    Some(Ok(Message::Pong(number))) => {
                        pulse.answered(&number);
                        None
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                    Some(Ok(_)) => None,
                }
            }
            Ok(()) = feeds.state.changed() => seen(role, &mut feeds.state),
            Ok(()) = feeds.show.changed() => seen_show(role, &mut feeds.show),
            Ok(()) = feeds.language.changed() => seen(role, &mut feeds.language),
            changed = roles.changed() => {
                let now = if changed.is_ok() { *roles.borrow_and_update() } else { None };
                let Some(now) = now else {
                    let close = CloseFrame { code: CLOSE_REMOVED, reason: "removed".into() };
                    deliver(&mut socket, Message::Close(Some(close))).await;
                    return;
                };
                let was = std::mem::replace(&mut role, now);
                if now != Role::Control {
                    holds.release_all();
                }
                peer.link.socket(now != Role::Pending);
                if !send(&mut socket, protocol::role(now)).await {
                    return;
                }
                // What it may see from now on.
                if was != now && now != Role::Pending && !send_latest(&mut socket, now, &mut feeds).await {
                    return;
                }
                None
            }
            Ok(()) = options.changed() => Some(protocol::options(&options.borrow_and_update())),
            Ok(()) = previews.changed() => {
                let report = previews.borrow_and_update().clone();
                report.and_then(|r| serde_json::to_string(&r).ok()).map(|r| protocol::event(PREVIEW_PROGRESS, &r))
            }
            Some(reply) = replied.recv() => {
                waiting -= 1;
                Some(reply)
            }
            _ = ping.tick() => Some(protocol::PING.to_owned()),
            _ = probe.tick() => {
                missed += 1;
                if missed > limits.missed_pings {
                    return;
                }
                None
            }
            _ = beat.tick() => {
                if !deliver(&mut socket, Message::Ping(pulse.ask())).await {
                    return;
                }
                None
            }
        };
        if let Some(frame) = frame {
            if !send(&mut socket, frame).await {
                return;
            }
            ping.reset();
        }
    }
}

/// The pings a device was sent and has not answered yet.
#[derive(Default)]
struct Pulse {
    last: u64,
    open: VecDeque<(u64, tokio::time::Instant)>,
}

impl Pulse {
    /// What the next ping carries.
    fn ask(&mut self) -> Bytes {
        self.last += 1;
        self.open.push_back((self.last, tokio::time::Instant::now()));
        Bytes::copy_from_slice(&self.last.to_be_bytes())
    }

    /// A pong came. It answers the pings before as well: a browser may leave those out.
    fn answered(&mut self, number: &[u8]) {
        let Ok(number) = number.try_into().map(u64::from_be_bytes) else { return };
        while self.open.front().is_some_and(|(asked, _)| *asked <= number) {
            self.open.pop_front();
        }
    }

    /// Nothing came through for so long that a call that comes now may be an old one ([`Limits::late`]).
    fn stood_still(&self, late: Duration) -> bool {
        self.open.front().is_some_and(|(_, at)| at.elapsed() > late)
    }
}

/// Which calls are taken now.
#[derive(Clone, Copy)]
struct Takes {
    /// Those that do something to the show.
    actions: bool,
    /// Those the show thread or the disk answers.
    questions: bool,
}

/// The newest frame of a feed, if the client may see it.
fn seen(role: Role, feed: &mut tokio::sync::watch::Receiver<Frame>) -> Option<String> {
    let frame = feed.borrow_and_update().clone();
    if role == Role::Pending {
        return None;
    }
    frame.map(|frame| frame.to_string())
}

/// The newest show, as the client may see it.
fn seen_show(role: Role, feed: &mut tokio::sync::watch::Receiver<Option<ShowFrame>>) -> Option<String> {
    let frame = feed.borrow_and_update().clone()?;
    match role {
        Role::Pending => None,
        Role::View => Some(frame.watching.to_string()),
        Role::Control => Some(frame.operating.to_string()),
    }
}

/// What a client gets on connecting (or with another role): the latest show and
/// state, if any are about.
async fn send_latest(socket: &mut WebSocket, role: Role, feeds: &mut Receivers) -> bool {
    for frame in [seen_show(role, &mut feeds.show), seen(role, &mut feeds.state)] {
        if let Some(frame) = frame
            && !send(socket, frame).await
        {
            return false;
        }
    }
    true
}

async fn send(socket: &mut WebSocket, frame: String) -> bool {
    deliver(socket, Message::Text(frame.into())).await
}

/// Sends `message`; `false` if the connection is gone or too slow.
async fn deliver(socket: &mut WebSocket, message: Message) -> bool {
    matches!(tokio::time::timeout(SEND_TIMEOUT, socket.send(message)).await, Ok(Ok(())))
}

/// How a client's message is answered.
enum Answer {
    Now(String),
    /// Through `replies`: the show thread answers it.
    Later,
    None,
}

/// Runs a call.
fn call(
    shared: &Arc<Shared>,
    client: &str,
    role: Role,
    text: &str,
    holds: &Holds,
    replies: &mpsc::UnboundedSender<String>,
    takes: Takes,
) -> Answer {
    let (id, cmd, args) = match serde_json::from_str(text) {
        Ok(ClientMessage::Call { id, cmd, args }) => (id, cmd, args),
        // That it came says it all (`Holds::heard`).
        Ok(ClientMessage::Holding) => return Answer::None,
        Err(e) => {
            return Answer::Now(protocol::reply::<()>(
                0,
                Err(AppError::RemoteBadCall { error: e.to_string() }.into()),
            ));
        }
    };
    let call = match protocol::decode(role, &cmd, args) {
        Ok(call) => call,
        Err(e) => return Answer::Now(protocol::reply::<()>(id, Err(e))),
    };
    let done = |result: Result<(), Error>| Answer::Now(protocol::reply(id, result));
    let taken = match call {
        Call::Action(_) | Call::Stopwatch(..) | Call::HoldCue(_, true) => takes.actions,
        Call::LocalPreview(_) | Call::GetShow => takes.questions,
        // Letting go is never too late.
        Call::HoldCue(_, false) | Call::SetOwnKeys(_) | Call::SetOwnBoard(_) | Call::GetLanguage => true,
    };
    if !taken {
        let is_question = matches!(call, Call::LocalPreview(_) | Call::GetShow);
        return done(Err(if is_question { AppError::NoReply } else { AppError::RemoteTooLate }.into()));
    }
    match call {
        // Fire-and-forget, as from the app's own buttons.
        Call::Action(action) => done(shared.backend.send(Request::Action(action))),
        Call::Stopwatch(watch, action) => {
            done(shared.backend.send(Request::Control(Control::Stopwatch { watch, action })))
        }
        // Its open pages hear of it through the registry (an `options` frame).
        Call::SetOwnKeys(keys) => done(shared.registry.set_keys(client, keys)),
        Call::SetOwnBoard(change) => done(shared.registry.arrange_board(client, change)),
        Call::HoldCue(cue, true) => done(holds.press(cue)),
        Call::HoldCue(cue, false) => done(holds.release(cue)),
        Call::GetLanguage => Answer::Now(protocol::reply(id, Ok((shared.language)()))),
        Call::LocalPreview(cue) => {
            if !shared.registry.may_preview(client) {
                return Answer::Now(protocol::reply::<()>(id, Err(AppError::RemoteNotAllowed.into())));
            }
            let (shared, client) = (shared.clone(), client.to_owned());
            // The show thread says how the cue sounds; the file is opened here, off the show thread.
            reply_later(id, replies, move || {
                let (sound, busy) =
                    shared.backend.ask_blocking(|reply| Request::RemotePreview(cue, reply), REPLY_TIMEOUT)?;
                let render = shared.previews.start(&client, sound, busy)?;
                let url = format!("/media/{}.wav", render.id);
                Ok(serde_json::json!({ "id": render.id, "url": url, "duration": render.duration }))
            });
            Answer::Later
        }
        Call::GetShow => {
            let backend = shared.backend.clone();
            reply_later(id, replies, move || {
                let event = backend.ask_blocking(Request::View, REPLY_TIMEOUT)?;
                let seen = view::ShowEvent::of(&event, role == Role::Control);
                serde_json::to_value(seen).map_err(|e| e.to_string().into())
            });
            Answer::Later
        }
    }
}

/// Answers call `id` with what `work` returns, on a thread where it may
/// block; always exactly one reply, also if it panics.
fn reply_later<T: Serialize>(
    id: u64,
    replies: &mpsc::UnboundedSender<String>,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) {
    let replies = replies.clone();
    tokio::task::spawn_blocking(move || {
        let reply = catch_unwind(AssertUnwindSafe(|| protocol::reply(id, work())))
            .unwrap_or_else(|_| protocol::reply::<()>(id, Err(AppError::RemoteCrashed.into())));
        let _ = replies.send(reply);
    });
}

/// A device's preview (`/media/<id>.wav`), whole or the part a `Range`
/// asks for; a part not rendered yet comes as it is rendered.
async fn media(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(found) = token(&headers).and_then(|token| shared.registry.lookup(&token)) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let render = file.strip_suffix(".wav").and_then(|id| shared.previews.get(id));
    let Some(render) = render.filter(|r| r.client == found.id && shared.registry.may_preview(&found.id))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    render.touch();
    let len = render.len;
    let asked = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let (status, range) = match asked.map(|r| byte_range(r, len)) {
        None => (StatusCode::OK, 0..len),
        Some(Some(range)) => (StatusCode::PARTIAL_CONTENT, range),
        Some(None) => {
            let mut refused = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{len}")) {
                refused.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return refused;
        }
    };
    let end = range.end;
    // Until the last part was handed out: waiting for the rest to be rendered is not idling.
    let answering = (peer.link.answering(), render.reading());
    let chunks = futures_util::stream::unfold((range.start, render.progress()), move |(at, mut progress)| {
        let _answering = &answering;
        let render = render.clone();
        async move {
            if at >= end {
                return None;
            }
            let want = (at + MEDIA_CHUNK).min(end);
            loop {
                let now = *progress.borrow_and_update();
                match now {
                    Progress::Ready(ready) if ready >= want => break,
                    Progress::Ready(_) if progress.changed().await.is_ok() => {}
                    // Failed or replaced: the player stops where it is.
                    _ => return Some((Err(std::io::Error::other("preview ended")), (end, progress))),
                }
            }
            render.touch();
            let reading = render.clone();
            let read = tokio::task::spawn_blocking(move || reading.read(at..want)).await;
            match read {
                Ok(Ok(bytes)) => Some((Ok(Bytes::from(bytes)), (want, progress))),
                _ => Some((Err(std::io::Error::other("preview unreadable")), (end, progress))),
            }
        }
    });
    let mut response = (status, Body::from_stream(chunks)).into_response();
    let set = response.headers_mut();
    set.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
    set.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    set.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(length) = HeaderValue::from_str(&(range.end - range.start).to_string()) {
        set.insert(header::CONTENT_LENGTH, length);
    }
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(value) = HeaderValue::from_str(&format!("bytes {}-{}/{len}", range.start, range.end - 1))
    {
        set.insert(header::CONTENT_RANGE, value);
    }
    response
}

/// The bytes a `Range` header (`bytes=a-b`, `bytes=a-`, `bytes=-n`) asks
/// for of `len`; `None` if it asks for none of them. Only the first range.
fn byte_range(header: &str, len: usize) -> Option<std::ops::Range<usize>> {
    let spec = header.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (from, to) = spec.split_once('-')?;
    let (from, to) = (from.trim(), to.trim());
    let range = if from.is_empty() {
        let suffix: usize = to.parse().ok()?;
        len.saturating_sub(suffix)..len
    } else {
        let start: usize = from.parse().ok()?;
        let end = if to.is_empty() { len } else { to.parse::<usize>().ok()?.saturating_add(1).min(len) };
        start..end
    };
    (range.start < range.end).then_some(range)
}

/// The device's token from its cookie.
fn token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        .map(str::to_owned)
}

fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST)?.to_str().ok()
}

/// The request comes from the remote page itself (its `Origin` is this
/// server).
fn same_origin(headers: &HeaderMap) -> bool {
    let origin = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok());
    match (origin, host(headers)) {
        (Some(origin), Some(host)) => origin == format!("http://{host}"),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
