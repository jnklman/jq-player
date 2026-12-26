//! The server on a free port, against a fake show thread: what a device
//! sees and may do in each role.

use std::sync::mpsc as std_mpsc;

use futures_util::{SinkExt, StreamExt};
use jq_core::Action;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

use super::*;
use crate::backend::{RuntimeState, ShowEvent};
use crate::session::ShowView;

/// A server with a fake show thread, which answers `get_show`, says a
/// preview plays the file at [`preview_file`] and passes on the actions it
/// gets.
struct Fixture {
    server: Server,
    hub: Hub,
    registry: Registry,
    actions: std_mpsc::Receiver<Action>,
}

/// Half a second of sound for the previews, once per test run.
fn preview_file() -> std::path::PathBuf {
    static FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("jq-remote-server-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::remote::render::tests::write_wav(&dir, 0.5)
    })
    .clone()
}

/// Previews with their files in a folder of the test's own.
fn test_previews() -> Arc<Previews> {
    let dir = std::env::temp_dir().join(format!("jq-remote-previews-{}", crate::random::random_hex(4)));
    Arc::new(Previews::new(dir))
}

fn fixture() -> Fixture {
    limited(Limits::default())
}

/// The same with limits of the test's own.
fn limited(limits: Limits) -> Fixture {
    let (tx, rx) = std_mpsc::channel::<Request>();
    let (seen, actions) = std_mpsc::channel();
    std::thread::spawn(move || {
        for request in rx {
            match request {
                Request::View(reply) => {
                    let view = ShowView {
                        name: "Show".into(),
                        path: "/secret/show.jqshow".into(),
                        ..ShowView::default()
                    };
                    let _ = reply.send(Ok(ShowEvent { revision: 1, view: Some(Box::new(view)) }));
                }
                Request::Action(action) => {
                    let _ = seen.send(action);
                }
                Request::RemotePreview(_, reply) => {
                    let sound = jq_core::PreviewSound {
                        path: preview_file(),
                        arranged: None,
                        start: 0.0,
                        end: None,
                        gain: 1.0,
                        pan: 0.0,
                        rate: 1.0,
                        pitch: 1.0,
                        fade_in: 0.0,
                        end_fade: 0.0,
                        fade_in_curve: jq_engine::Curve::LINEAR,
                        end_fade_curve: jq_engine::Curve::LINEAR,
                        effects: Vec::new(),
                    };
                    let _ = reply.send(Ok((sound, false)));
                }
                _ => {}
            }
        }
    });
    let (hub, registry) = (Hub::default(), Registry::detached());
    let assets: Assets = Arc::new(|path: &str| match path {
        "index.html" => Some(Asset { bytes: b"<!doctype html>remote".to_vec(), mime: "text/html".into() }),
        "secret.txt" => Some(Asset { bytes: b"secret".to_vec(), mime: "text/plain".into() }),
        _ => None,
    });
    let shared = Shared {
        backend: Backend::new(tx),
        hub: hub.clone(),
        registry: registry.clone(),
        assets,
        instance: "instance".into(),
        language: Arc::new(|| LanguageInfo { setting: "auto".into(), resolved: "en" }),
        previews: test_previews(),
        limits,
    };
    let server = Server::start(0, Arc::new(shared), |e| panic!("server failed: {e}")).unwrap();
    Fixture { server, hub, registry, actions }
}

struct HttpResponse {
    status: u16,
    head: String,
    body: String,
}

/// A plain HTTP/1.1 request, `Connection: close`.
async fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    // A preview's body is not text; only its header and ASCII parts are looked at.
    let response = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    HttpResponse { status, head: head.to_owned(), body: body.to_owned() }
}

fn origin(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Asks to join as `name`; the cookie (`jq_remote=…`) and the device's id.
async fn join(port: u16, name: &str) -> (String, String) {
    let body = serde_json::json!({ "name": name }).to_string();
    let origin = origin(port);
    let headers = [("Origin", origin.as_str()), ("Content-Type", "application/json")];
    let response = http(port, "POST", "/api/join", &headers, &body).await;
    assert_eq!(response.status, 200, "{}", response.body);
    let cookie = response
        .head
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .expect("a cookie")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let me: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(me["role"], "pending");
    (cookie, me["id"].as_str().unwrap().to_owned())
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(port: u16, cookie: Option<&str>, origin: &str) -> Result<Socket, tungstenite::Error> {
    let mut request = format!("ws://127.0.0.1:{port}/ws").into_client_request().unwrap();
    request.headers_mut().insert("Origin", origin.parse().unwrap());
    if let Some(cookie) = cookie {
        request.headers_mut().insert("Cookie", cookie.parse().unwrap());
    }
    tokio_tungstenite::connect_async(request).await.map(|(socket, _)| socket)
}

/// The next frame other than a ping, as JSON.
async fn next(socket: &mut Socket) -> serde_json::Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("a frame in time")
            .expect("open")
            .expect("no error");
        if let tungstenite::Message::Text(text) = message {
            let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
            if frame["type"] != "ping" {
                return frame;
            }
        }
    }
}

async fn call(socket: &mut Socket, id: u64, cmd: &str, args: serde_json::Value) -> serde_json::Value {
    let frame = serde_json::json!({ "type": "call", "id": id, "cmd": cmd, "args": args });
    socket.send(tungstenite::Message::Text(frame.to_string().into())).await.unwrap();
    loop {
        let frame = next(socket).await;
        if frame["type"] == "reply" {
            assert_eq!(frame["id"], id);
            return frame;
        }
    }
}

#[tokio::test]
async fn a_device_is_let_in_to_watch_then_to_operate_then_removed() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, id) = join(port, "FOH tablet").await;
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    let hello = next(&mut socket).await;
    assert_eq!(
        (&hello["type"], &hello["role"], &hello["instance"], &hello["client"]),
        (&"hello".into(), &"pending".into(), &"instance".into(), &id.clone().into())
    );
    let reply = call(&mut socket, 1, "get_show", serde_json::json!({})).await;
    assert_eq!(reply["err"]["kind"], "remote_not_allowed", "a request sees nothing");

    f.registry.set_role(&id, Role::View).unwrap();
    assert_eq!(next(&mut socket).await, serde_json::json!({ "type": "role", "role": "view" }));
    let reply = call(&mut socket, 2, "get_show", serde_json::json!({})).await;
    assert_eq!((&reply["ok"]["revision"], &reply["ok"]["view"]["name"]), (&1.into(), &"Show".into()));
    assert!(!reply.to_string().contains("secret"), "only what the page shows: {reply}");
    f.hub.state(&RuntimeState::default(), &jq_show::Show::default());
    let event = next(&mut socket).await;
    assert_eq!((&event["name"], &event["payload"]["playhead"]), (&"state".into(), &serde_json::Value::Null));
    let go = serde_json::json!({ "action": { "action": "go" } });
    let reply = call(&mut socket, 3, "action", go.clone()).await;
    assert_eq!(reply["err"]["kind"], "remote_not_allowed", "watching only");

    f.registry.set_role(&id, Role::Control).unwrap();
    assert_eq!(next(&mut socket).await["role"], "control");
    let reply = call(&mut socket, 4, "action", go).await;
    assert_eq!(reply["ok"], serde_json::Value::Null);
    assert!(matches!(f.actions.recv_timeout(Duration::from_secs(5)), Ok(Action::Go)));
    assert!(f.actions.try_recv().is_err(), "the refused GO never reached the show thread");
    let edit = call(&mut socket, 5, "edit", serde_json::json!({ "op": { "op": "undo" } })).await;
    assert_eq!(edit["err"]["kind"], "remote_not_allowed", "never editing");
    let f1 = serde_json::json!({ "keys": [{ "chord": { "code": "F1" }, "action": "go" }] });
    let reply = call(&mut socket, 6, "set_own_keys", f1).await;
    assert_eq!(reply["ok"], serde_json::Value::Null);
    let keys = next(&mut socket).await;
    assert_eq!((&keys["type"], &keys["keys"][0]["chord"]["code"]), (&"options".into(), &"F1".into()));
    assert_eq!(f.registry.status().clients[0].keys.as_ref().map(Vec::len), Some(1));

    f.registry.remove(&id).unwrap();
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next()).await.unwrap() {
            Some(Ok(tungstenite::Message::Close(frame))) => break frame,
            Some(Ok(_)) => continue,
            other => panic!("closed without a frame: {other:?}"),
        }
    };
    assert_eq!(u16::from(closed.unwrap().code), CLOSE_REMOVED);
    assert!(connect(port, Some(&cookie), &origin(port)).await.is_err(), "its token is worth nothing now");
}

/// Whatever becomes of a page, what it held is released: let go, its device demoted, its connection gone, and silent.
#[tokio::test]
async fn a_held_button_never_outlasts_the_page_that_holds_it() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, id) = join(port, "Tablet").await;
    f.registry.set_role(&id, Role::Control).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    next(&mut socket).await;
    let cue = jq_show::CueId::new();
    let hold = |held: bool| serde_json::json!({ "cue": cue, "held": held });
    let did = || f.actions.recv_timeout(Duration::from_millis(800)).ok();

    call(&mut socket, 1, "hold_cue", hold(true)).await;
    assert_eq!(did(), Some(Action::StartCue(cue)));
    call(&mut socket, 2, "hold_cue", hold(false)).await;
    assert_eq!(did(), Some(Action::ReleaseCue(cue)));

    call(&mut socket, 3, "hold_cue", hold(true)).await;
    f.registry.set_role(&id, Role::View).unwrap();
    while next(&mut socket).await["type"] != "role" {}
    assert_eq!(
        [did(), did()],
        [Some(Action::StartCue(cue)), Some(Action::ReleaseCue(cue))],
        "may only watch"
    );
    let reply = call(&mut socket, 4, "hold_cue", hold(false)).await;
    assert_eq!(reply["err"]["kind"], "remote_not_allowed");
    assert_eq!(did(), None, "released already");

    f.registry.set_role(&id, Role::Control).unwrap();
    call(&mut socket, 5, "hold_cue", hold(true)).await;
    let holding = serde_json::json!({ "type": "holding" }).to_string();
    socket.send(tungstenite::Message::Text(holding.into())).await.unwrap();
    assert_eq!([did(), did()], [Some(Action::StartCue(cue)), None]);
    drop(socket);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(did(), Some(Action::ReleaseCue(cue)), "the connection ended");
}

#[tokio::test]
async fn a_device_arranges_the_soundboard_for_itself() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, id) = join(port, "Tablet").await;
    f.registry.set_role(&id, Role::Control).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    assert_eq!(next(&mut socket).await["boards"], serde_json::json!([]));
    let (show, page, button) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
        "00000000-0000-0000-0000-000000000001",
    );
    let cells = serde_json::json!({ button: { "column": 1, "row": 2 } });
    let change = serde_json::json!({ "show": show, "page": page, "cells": cells });
    assert_eq!(call(&mut socket, 1, "set_own_board", change).await["ok"], serde_json::Value::Null);
    let boards = serde_json::json!([{ "show": show, "pages": { page: cells } }]);
    assert_eq!(next(&mut socket).await["boards"], boards);
    drop(socket);
    let mut again = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    assert_eq!(next(&mut again).await["boards"], boards, "kept");
}

#[tokio::test]
async fn a_device_previews_a_cue_only_if_the_host_lets_it() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, id) = join(port, "Sound desk").await;
    f.registry.set_role(&id, Role::View).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    assert_eq!(next(&mut socket).await["preview"], false);
    let cue = serde_json::json!({ "cue": "00000000-0000-0000-0000-000000000000" });
    let reply = call(&mut socket, 1, "local_preview", cue.clone()).await;
    assert_eq!(reply["err"]["kind"], "remote_not_allowed", "not without the host's leave");

    f.registry.set_preview(&id, true).unwrap();
    let options = next(&mut socket).await;
    assert_eq!((&options["type"], &options["preview"]), (&"options".into(), &true.into()));
    let reply = call(&mut socket, 2, "local_preview", cue).await;
    let url = reply["ok"]["url"].as_str().expect("a url").to_owned();
    let preview = reply["ok"]["id"].clone();
    let done = loop {
        let event = next(&mut socket).await;
        if event["name"] == "preview_progress" && event["payload"]["done"] == true {
            break event["payload"].clone();
        }
    };
    assert_eq!(done["id"], preview, "the device hears how far its preview got");
    assert!((reply["ok"]["duration"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    // 0.5 s at 48 kHz, 4 bytes a frame, and the header.
    let len = 44 + 24_000 * 4;

    let whole = http(port, "GET", &url, &[("Cookie", &cookie)], "").await;
    assert_eq!(whole.status, 200);
    assert!(whole.head.to_lowercase().contains("content-type: audio/wav"));
    assert!(whole.head.to_lowercase().contains(&format!("content-length: {len}")));
    let part = http(port, "GET", &url, &[("Cookie", &cookie), ("Range", "bytes=0-3")], "").await;
    assert_eq!((part.status, part.body.as_str()), (206, "RIFF"));
    assert!(part.head.to_lowercase().contains(&format!("content-range: bytes 0-3/{len}")));
    let past = http(port, "GET", &url, &[("Cookie", &cookie), ("Range", &format!("bytes={len}-"))], "").await;
    assert_eq!(past.status, 416);

    let (other, _) = join(port, "Phone").await;
    assert_eq!(http(port, "GET", &url, &[("Cookie", &other)], "").await.status, 404, "not another device's");
    assert_eq!(http(port, "GET", &url, &[], "").await.status, 401);
    f.registry.set_preview(&id, false).unwrap();
    assert_eq!(http(port, "GET", &url, &[("Cookie", &cookie)], "").await.status, 404, "leave taken back");
}

#[test]
fn ranges_are_read_as_browsers_send_them() {
    assert_eq!(byte_range("bytes=0-", 100), Some(0..100));
    assert_eq!(byte_range("bytes=10-19", 100), Some(10..20));
    assert_eq!(byte_range("bytes=90-200", 100), Some(90..100));
    assert_eq!(byte_range("bytes=-10", 100), Some(90..100));
    assert_eq!(byte_range("bytes=0-1, 5-6", 100), Some(0..2));
    assert_eq!(byte_range("bytes=100-", 100), None);
    assert_eq!(byte_range("items=0-1", 100), None);
}

#[tokio::test]
async fn only_the_remote_page_with_a_token_may_connect() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, _) = join(port, "Phone").await;
    let refused = |result: Result<Socket, tungstenite::Error>| match result {
        Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
        other => panic!("not refused: {:?}", other.map(|_| ())),
    };
    assert_eq!(refused(connect(port, Some(&cookie), "http://evil.example").await), 403);
    assert_eq!(refused(connect(port, None, &origin(port)).await), 401);
    assert_eq!(refused(connect(port, Some("jq_remote=guessed"), &origin(port)).await), 401);
    let headers = [("Origin", "http://evil.example"), ("Content-Type", "application/json")];
    let foreign = http(port, "POST", "/api/join", &headers, r#"{"name":"x"}"#).await;
    assert_eq!(foreign.status, 403, "no requests from other sites");
}

#[tokio::test]
async fn the_page_is_served_but_nothing_outside_its_folder() {
    let f = fixture();
    let port = f.server.port();
    let page = http(port, "GET", "/", &[], "").await;
    assert_eq!((page.status, page.body.as_str()), (200, "<!doctype html>remote"));
    assert!(page.head.to_lowercase().contains("cache-control: no-cache"));
    assert_eq!(http(port, "GET", "/assets/../secret.txt", &[], "").await.status, 404);
    assert_eq!(http(port, "GET", "/assets/missing.js", &[], "").await.status, 404);
    let me = http(port, "GET", "/api/me", &[], "").await;
    assert_eq!(me.body, "null", "unknown without a cookie");
}

/// What a server needs, with its requests going to `backend`.
fn shared(backend: std_mpsc::Sender<Request>) -> Arc<Shared> {
    Arc::new(Shared {
        backend: Backend::new(backend),
        hub: Hub::default(),
        registry: Registry::detached(),
        assets: Arc::new(|_: &str| None),
        instance: String::new(),
        language: Arc::new(crate::language::current),
        previews: test_previews(),
        limits: Limits::default(),
    })
}

#[test]
fn a_taken_port_is_an_error_not_a_crash() {
    let f = fixture();
    let taken = f.server.port();
    // Windows lets a second socket bind to 0.0.0.0 next to a specific one, but not twice to the same.
    assert!(Server::start(taken, shared(std_mpsc::channel().0), |_| {}).is_err());
}

/// The show thread stops the server (another port, switched off), maybe while
/// a page waits for an answer of that very thread.
#[tokio::test]
async fn stopping_does_not_wait_for_calls_under_way() {
    let (backend, requests) = std_mpsc::channel();
    let shared = shared(backend);
    let server = Server::start(0, shared.clone(), |e| panic!("server failed: {e}")).unwrap();
    let port = server.port();
    let (cookie, id) = join(port, "Tablet").await;
    shared.registry.set_role(&id, Role::View).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    for id in 0..10 {
        let frame = serde_json::json!({ "type": "call", "id": id, "cmd": "get_show" }).to_string();
        socket.send(tungstenite::Message::Text(frame.into())).await.unwrap();
    }
    let taken: Vec<Request> =
        std::iter::from_fn(|| requests.recv_timeout(Duration::from_millis(300)).ok()).collect();
    assert_eq!(taken.len(), MAX_WAITING, "the others are refused");

    let began = std::time::Instant::now();
    drop(server);
    assert!(began.elapsed() < STOP_WAIT / 2, "took {:?}", began.elapsed());
    // Its port is free again at once.
    Server::start(port, shared, |_| {}).unwrap();
}

#[tokio::test]
async fn calls_are_answered_again_once_others_are_done_and_huge_ones_end_the_connection() {
    let f = fixture();
    let port = f.server.port();
    let (cookie, id) = join(port, "Tablet").await;
    f.registry.set_role(&id, Role::View).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    for id in 0..3 * MAX_WAITING as u64 {
        assert_eq!(call(&mut socket, id, "get_show", serde_json::json!({})).await["ok"]["revision"], 1);
    }
    let huge = "x".repeat(MAX_MESSAGE + 1);
    socket.send(tungstenite::Message::Text(huge.into())).await.unwrap();
    let ended = async {
        while let Some(Ok(message)) = socket.next().await {
            assert!(!message.to_string().contains("reply"), "not answered");
        }
    };
    tokio::time::timeout(Duration::from_secs(5), ended).await.expect("cut off");
}

/// A page shows that its connection is lost while what was tapped is still on its way; the network brings it later.
#[tokio::test]
async fn a_go_the_network_held_back_is_not_carried_out() {
    let limits = Limits {
        late: Duration::from_millis(300),
        ping: Duration::from_millis(50),
        missed_pings: u32::MAX,
        ..Limits::default()
    };
    let f = limited(limits);
    let port = f.server.port();
    let (cookie, id) = join(port, "Phone").await;
    f.registry.set_role(&id, Role::Control).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    let go = || serde_json::json!({ "action": { "action": "go" } });
    let hold = |held: bool| serde_json::json!({ "cue": jq_show::CueId(uuid::Uuid::nil()), "held": held });
    let did = || f.actions.recv_timeout(Duration::from_millis(100)).ok();
    assert_eq!(call(&mut socket, 1, "hold_cue", hold(true)).await["ok"], serde_json::Value::Null);
    assert!(matches!(did(), Some(Action::StartCue(_))));

    // Nothing is read, so no ping is answered.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let frame = |id: u64, cmd: &str, args| {
        let frame = serde_json::json!({ "type": "call", "id": id, "cmd": cmd, "args": args });
        tungstenite::Message::Text(frame.to_string().into())
    };
    socket.feed(frame(2, "action", go())).await.unwrap();
    socket.send(frame(3, "hold_cue", hold(false))).await.unwrap();
    assert!(matches!(did(), Some(Action::ReleaseCue(_))), "what is held is let go of all the same");
    assert_eq!(did(), None, "no GO");

    // Read, and so answered, again.
    while next(&mut socket).await["id"] != 3 {}
    for id in 4..8 {
        call(&mut socket, id, "get_language", serde_json::json!({})).await;
    }
    assert_eq!(call(&mut socket, 9, "action", go()).await["ok"], serde_json::Value::Null);
    assert_eq!(did(), Some(Action::Go));
}

#[tokio::test]
async fn a_stop_does_not_wait_behind_questions_nobody_answers() {
    let (backend, requests) = std_mpsc::channel();
    let shared = shared(backend);
    let server = Server::start(0, shared.clone(), |e| panic!("server failed: {e}")).unwrap();
    let port = server.port();
    let (cookie, id) = join(port, "Tablet").await;
    shared.registry.set_role(&id, Role::Control).unwrap();
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    for id in 0..MAX_WAITING {
        let frame = serde_json::json!({ "type": "call", "id": id, "cmd": "get_show" }).to_string();
        socket.send(tungstenite::Message::Text(frame.into())).await.unwrap();
    }
    let stop = serde_json::json!({ "action": { "action": "stop_all" } });
    assert_eq!(call(&mut socket, 9, "action", stop).await["ok"], serde_json::Value::Null);
    let got: Vec<Request> = requests.try_iter().collect();
    assert!(got.iter().any(|request| matches!(request, Request::Action(Action::StopAll))));
}

/// Long enough for whatever must happen in a test.
const PATIENCE: Duration = Duration::from_secs(20);

async fn raw(port: u16) -> tokio::net::TcpStream {
    tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap()
}

/// Waits until the server ended the connection.
async fn ended(stream: &mut tokio::net::TcpStream) {
    let mut bytes = Vec::new();
    // Cut off with bytes still unread it is reset instead of closed.
    let _ =
        tokio::time::timeout(PATIENCE, stream.read_to_end(&mut bytes)).await.expect("ended by the server");
}

#[tokio::test]
async fn a_connection_that_asks_nothing_or_never_to_the_end_is_closed() {
    let limits =
        Limits { idle: Duration::from_millis(50), request: Duration::from_millis(50), ..Limits::default() };
    let f = limited(limits);
    let port = f.server.port();
    ended(&mut raw(port).await).await;

    // Kept open after its answer, for the next request, but not for ever.
    let mut kept = raw(port).await;
    kept.write_all(b"GET /api/me HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    ended(&mut kept).await;

    // A byte now and then does not keep a request going.
    let mut slow = raw(port).await;
    slow.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nX-Slow: ").await.unwrap();
    let trickle = async {
        while slow.write_all(b"x").await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(PATIENCE, trickle).await.expect("ended by the server");

    // Nor one whose body never comes.
    let mut body = raw(port).await;
    let head = format!(
        "POST /api/join HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {}\r\n\
         Content-Type: application/json\r\nContent-Length: 20\r\n\r\n{{",
        origin(port)
    );
    body.write_all(head.as_bytes()).await.unwrap();
    ended(&mut body).await;
    assert!(f.registry.status().clients.is_empty());
}

#[tokio::test]
async fn idle_connections_make_room_for_a_device() {
    let f = limited(Limits { per_address: 3, ..Limits::default() });
    let port = f.server.port();
    let (cookie, _) = join(port, "Phone").await;
    let mut idle = Vec::new();
    for _ in 0..5 {
        idle.push(raw(port).await);
    }
    let mut socket = connect(port, Some(&cookie), &origin(port)).await.expect("let in");
    assert_eq!(next(&mut socket).await["type"], "hello");
    // The three longest open ones had to go: two for the others, one for the device.
    for stream in &mut idle[..3] {
        ended(stream).await;
    }
}

/// Until the device has `count` open connections.
async fn connected(registry: &Registry, count: usize) {
    let reached = async {
        while registry.status().clients[0].connected != count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, reached).await.expect("the connections counted");
}

#[tokio::test]
async fn a_silent_page_stays_connected_and_a_vanished_one_is_closed() {
    let limits = Limits { ping: Duration::from_millis(10), missed_pings: 100, ..Limits::default() };
    let f = limited(limits);
    let port = f.server.port();
    let (cookie, id) = join(port, "Phone").await;
    f.registry.set_role(&id, Role::View).unwrap();
    // Nobody reads this one any more, so its pings stay unanswered.
    let _vanished = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    let mut page = connect(port, Some(&cookie), &origin(port)).await.unwrap();
    connected(&f.registry, 2).await;
    // The browser answers the pings while the page itself says nothing.
    let mut pings = 0;
    while pings <= 2 * limits.missed_pings {
        let message = tokio::time::timeout(PATIENCE, page.next()).await.unwrap();
        pings += u32::from(matches!(message.expect("still open").unwrap(), tungstenite::Message::Ping(_)));
    }
    assert_eq!(call(&mut page, 1, "get_show", serde_json::json!({})).await["ok"]["revision"], 1);
    connected(&f.registry, 1).await;
}

#[tokio::test]
async fn dead_connections_of_a_device_do_not_keep_it_out() {
    // They are never closed for their missing answers here, only to make room.
    let limits = Limits {
        per_address: 3,
        ping: Duration::from_millis(20),
        missed_pings: u32::MAX,
        ..Limits::default()
    };
    let f = limited(limits);
    let port = f.server.port();
    let (cookie, id) = join(port, "Phone").await;
    f.registry.set_role(&id, Role::Control).unwrap();
    let mut dead = Vec::new();
    for _ in 0..limits.per_address {
        dead.push(connect(port, Some(&cookie), &origin(port)).await.unwrap());
    }
    tokio::time::sleep(limits.ping * 4).await;
    let mut back = connect(port, Some(&cookie), &origin(port)).await.expect("let in again");
    assert_eq!(next(&mut back).await["role"], "control");
    connected(&f.registry, limits.per_address).await;
}
