//! OSC over UDP: sending OSC cues and turning incoming messages into the
//! same actions as keyboard and MIDI (`/go`, `/cue/{Q#}/start`, …).

use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jq_i18n::Detail;
use jq_show::{BoardPage, ButtonContent, Cell, OscArg, OscMessage, PositionTo, Show, StopwatchAction};
use rosc::{OscPacket, OscType};

use crate::runner::{Action, Control, stopwatch_named};
use crate::settings::LocalSettings;

/// How often the listener checks whether it should stop.
const LISTEN_POLL: Duration = Duration::from_millis(200);
/// Largest UDP datagram.
const MAX_PACKET: usize = 65_536;
/// Bundles in a packet, and arrays within each other, at most: far more than any
/// desk sends, far fewer than overflow the stack.
const MAX_NESTING: usize = 200;
/// How long a looked-up host name is used before it is looked up again.
const RESOLVE_TTL: Duration = Duration::from_secs(60);

/// Where OSC packets go; a trait so tests can record them.
pub trait OscOut: Send {
    /// `target` is `host:port`.
    fn send(&self, target: &str, packet: &[u8]) -> Result<(), Detail>;
}

/// Host name → address (or why there is none), and when it was looked up.
type Lookups = Mutex<HashMap<String, (Result<SocketAddr, Detail>, Instant)>>;

/// Sends from one unbound UDP socket; never waits for the network. Host
/// names are looked up on a thread of their own, as a lookup can take
/// seconds; messages to a name not looked up yet are sent from there, so a
/// failed lookup is reported by the next message to that name.
pub struct UdpOut {
    socket: Arc<UdpSocket>,
    lookups: Arc<Lookups>,
    /// Messages handed to the lookup thread and not sent yet; while there
    /// are any, the next ones queue behind them, keeping their order.
    queued: Arc<AtomicUsize>,
    resolver: Sender<(String, Vec<u8>)>,
}

impl UdpOut {
    pub fn new() -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        // Some desks listen on the broadcast address.
        socket.set_broadcast(true)?;
        let socket = Arc::new(socket);
        let lookups = Arc::new(Lookups::default());
        let queued = Arc::new(AtomicUsize::new(0));
        let (resolver, requests) = mpsc::channel::<(String, Vec<u8>)>();
        let (out, cache, waiting) = (socket.clone(), lookups.clone(), queued.clone());
        std::thread::Builder::new().name("jq-osc-out".into()).spawn(move || {
            for (target, packet) in requests {
                let addr = lookup(&cache, &target, Instant::now()).unwrap_or_else(|| {
                    let found = resolve(&target);
                    cache
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(target, (found.clone(), Instant::now()));
                    found
                });
                if let Ok(addr) = addr {
                    let _ = out.send_to(&packet, addr);
                }
                waiting.fetch_sub(1, Ordering::AcqRel);
            }
        })?;
        Ok(Self { socket, lookups, queued, resolver })
    }
}

impl OscOut for UdpOut {
    fn send(&self, target: &str, packet: &[u8]) -> Result<(), Detail> {
        let send = |addr| {
            self.socket.send_to(packet, addr).map(|_| ()).map_err(|e| Detail::text(format!("{target}: {e}")))
        };
        if let Ok(addr) = target.parse::<SocketAddr>() {
            return send(addr);
        }
        if self.queued.load(Ordering::Acquire) == 0
            && let Some(addr) = lookup(&self.lookups, target, Instant::now())
        {
            return send(addr?);
        }
        self.queued.fetch_add(1, Ordering::AcqRel);
        self.resolver.send((target.to_owned(), packet.to_vec())).map_err(|_| {
            self.queued.fetch_sub(1, Ordering::AcqRel);
            Detail::OscSenderStopped { target: target.to_owned() }
        })
    }
}

/// A recent lookup of `target`, if there is one.
fn lookup(lookups: &Lookups, target: &str, now: Instant) -> Option<Result<SocketAddr, Detail>> {
    let lookups = lookups.lock().unwrap_or_else(PoisonError::into_inner);
    let (addr, at) = lookups.get(target)?;
    (now.duration_since(*at) < RESOLVE_TTL).then(|| addr.clone())
}

/// Looks up `host:port`; the socket sends over IPv4, so that address wins.
fn resolve(target: &str) -> Result<SocketAddr, Detail> {
    let addrs: Vec<SocketAddr> =
        target.to_socket_addrs().map_err(|e| Detail::text(format!("{target}: {e}")))?.collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .copied()
        .ok_or_else(|| Detail::OscAddressNotFound { target: target.to_owned() })
}

pub fn encode(message: &OscMessage) -> Result<Vec<u8>, Detail> {
    if !message.address.starts_with('/') {
        return Err(Detail::OscAddressSlash { address: message.address.clone() });
    }
    let args = message
        .args
        .iter()
        .map(|a| match a {
            OscArg::Int(i) => OscType::Int(*i),
            OscArg::Float(f) => OscType::Float(*f),
            OscArg::String(s) => OscType::String(s.clone()),
        })
        .collect();
    let packet = OscPacket::Message(rosc::OscMessage { addr: message.address.clone(), args });
    rosc::encoder::encode(&packet).map_err(|e| Detail::OscEncodeFailed { error: e.to_string() })
}

/// `host:port` of a show device, with this machine's override from
/// `local.settings`. `None` if the show has no such device.
pub fn device_target(show: &Show, settings: &LocalSettings, device: &str) -> Option<String> {
    if let Some(target) = settings.osc_hosts.get(device) {
        return Some(target.clone());
    }
    let d = show.devices.iter().find(|d| d.id == device)?;
    // IPv6 addresses need brackets before the port.
    Some(if d.host.contains(':') {
        format!("[{}]:{}", d.host, d.port)
    } else {
        format!("{}:{}", d.host, d.port)
    })
}

/// True if a packet may hold bundles or arrays so deep within each other that
/// decoding it (or freeing the result) would overflow the stack and end the
/// program. Counts bytes that may as well be text, so it can only be too strict.
fn is_nested_too_deep(packet: &[u8]) -> bool {
    let bundles = packet.windows(8).filter(|w| w == b"#bundle\0").count();
    let (mut arrays, mut deepest) = (0usize, 0);
    for byte in packet {
        match byte {
            b'[' => arrays += 1,
            b']' => arrays = arrays.saturating_sub(1),
            _ => {}
        }
        deepest = deepest.max(arrays);
    }
    bundles.max(deepest) > MAX_NESTING
}

/// All messages of a packet (bundles flattened) as address and arguments; none
/// of one that is damaged.
pub fn decode(packet: &[u8]) -> Vec<(String, Vec<OscType>)> {
    fn flatten(packet: OscPacket, out: &mut Vec<(String, Vec<OscType>)>) {
        match packet {
            OscPacket::Message(m) => out.push((m.addr, m.args)),
            OscPacket::Bundle(b) => b.content.into_iter().for_each(|p| flatten(p, out)),
        }
    }
    let mut out = Vec::new();
    if is_nested_too_deep(packet) {
        return out;
    }
    if let Ok((_, packet)) = rosc::decoder::decode_udp(packet) {
        flatten(packet, &mut out);
    }
    out
}

/// What an incoming message asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Action(Action),
    Control(Control),
    /// Brings back the show as last saved (unsaved edits undone, as one undo step), then [`Action::ResetShow`].
    ResetEdits,
}

/// A number argument (int or float).
fn number(arg: Option<&OscType>) -> Option<f64> {
    match arg? {
        OscType::Int(i) => Some(*i as f64),
        OscType::Long(i) => Some(*i as f64),
        OscType::Float(f) => Some(*f as f64),
        OscType::Double(d) => Some(*d),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

/// Maps an incoming message to an action or a control:
/// `/go`, `/go/{Q#}` and `/go "Q#"` (playhead to the cue, then GO), `/stop` (also `/hardStop`), `/panic`, `/fade`,
/// `/fade/{secs}` (over that time), `/oops`, `/reset` (stop, playhead to the top), `/reset/edits` (also unsaved
/// edits undone), `/pause`, `/resume`, `/pausetoggle`, `/playhead/next|previous|nextscene|previousscene|active`,
/// `/select/…` (the same), `/loadAt secs` and `/startAt secs` (the cue at the playhead),
/// `/cue/{Q#}/start|stop|fade|playhead|select|pause|resume|pausetoggle|restart|exitloop|keep|cancelfollow`,
/// `/cue/{Q#}/fade/{secs}`, `/cue/{Q#}/reset [secs]`, `/cue/{Q#}/volume dB [secs]`,
/// `/cue/{Q#}/volume/relative dB [secs]`, `/cue/{Q#}/pan -1…1 [secs]`, `/cue/{Q#}/position secs`,
/// `/cue/{Q#}/position/relative secs`, `/cue/{Q#}/rate percent [secs]`, `/cue/{Q#}/rate/relative points [secs]`,
/// `/cue/{Q#}/transpose semitones [secs]`, `/cue/{Q#}/loadAt secs`, `/cue/{Q#}/startAt secs`, `/cue/{Q#}/mark n`,
/// `/select/{Q#}`, `/stopwatch/{name}/start|stop|reset|restart`, `/board/press/{page}/{cell}`, `/board/fade`,
/// `/board/stop`, `/board/page/next|previous|{page}`. For addresses without a value a first argument of 0 is a button
/// release and is ignored, so a desk button does not fire twice; a soundboard button takes it as its release.
///
/// What starts a cue or puts the playhead on it (start, go, restart, playhead, select, loadAt, startAt) finds it in the
/// main list; what acts on a cue that runs (stops, fades, pauses, loops, levels, position …) finds it inside groups
/// too.
pub fn incoming(show: &Show, address: &str, args: &[OscType]) -> Option<Incoming> {
    let parts: Vec<&str> = address.trim_matches('/').split('/').collect();
    let listed = |number: &str| show.cues.iter().find(|c| c.number == number).map(|c| c.id);
    let cue = |number: &str| show.all().into_iter().find(|c| c.number == number).map(|c| c.id);
    let value = number(args.first());
    let fade = number(args.get(1)).unwrap_or(0.0).max(0.0);
    let control = |c: Control| Some(Incoming::Control(c));
    // Addresses that carry a value, where 0 is one.
    match parts[..] {
        ["cue", n, "volume"] => {
            return control(Control::Volume { cue: cue(n)?, db: value?, fade, relative: false });
        }
        // As if its GO had been that many seconds ago; without a cue, the one at the playhead.
        ["cue", n, "loadAt" | "loadat"] => {
            return control(Control::LoadAt { cue: Some(listed(n)?), secs: value.filter(|s| *s >= 0.0)? });
        }
        ["cue", n, "startAt" | "startat"] => {
            return control(Control::StartAt { cue: Some(listed(n)?), secs: value.filter(|s| *s >= 0.0)? });
        }
        ["loadAt" | "loadat"] => {
            return control(Control::LoadAt { cue: None, secs: value.filter(|s| *s >= 0.0)? });
        }
        ["startAt" | "startat"] => {
            return control(Control::StartAt { cue: None, secs: value.filter(|s| *s >= 0.0)? });
        }
        ["cue", n, "volume", "relative"] => {
            return control(Control::Volume { cue: cue(n)?, db: value?, fade, relative: true });
        }
        ["cue", n, "pan"] => {
            return control(Control::Pan { cue: cue(n)?, pan: value?, fade, relative: false });
        }
        ["cue", n, "position"] => {
            return control(Control::Position { cue: cue(n)?, to: PositionTo::Absolute { secs: value? } });
        }
        ["cue", n, "position", "relative"] => {
            return control(Control::Position { cue: cue(n)?, to: PositionTo::Relative { secs: value? } });
        }
        ["cue", n, "mark"] => {
            let index = value.filter(|v| *v >= 1.0)? as usize;
            return control(Control::Position { cue: cue(n)?, to: PositionTo::Mark { index } });
        }
        ["cue", n, "reset"] => {
            return control(Control::Reset { cue: cue(n)?, fade: value.unwrap_or(0.0).max(0.0) });
        }
        ["cue", n, "rate"] => {
            let rate = Some(value?);
            return control(Control::Rate { cue: cue(n)?, rate, transpose: None, relative: false, fade });
        }
        ["cue", n, "rate", "relative"] => {
            let rate = Some(value?);
            return control(Control::Rate { cue: cue(n)?, rate, transpose: None, relative: true, fade });
        }
        ["cue", n, "transpose"] => {
            let transpose = Some(value?);
            return control(Control::Rate { cue: cue(n)?, rate: None, transpose, relative: false, fade });
        }
        _ => {}
    }
    // `/go "Q#"`: QLab's form, the number as a string (a number argument is a button's press or release).
    if let (["go"], Some(OscType::String(number))) = (&parts[..], args.first()) {
        return Some(Incoming::Action(Action::GoCue(listed(number.trim())?)));
    }
    let released = match args.first() {
        Some(OscType::Int(0) | OscType::Long(0) | OscType::Bool(false)) => true,
        Some(OscType::Float(f)) => *f == 0.0,
        Some(OscType::Double(d)) => *d == 0.0,
        _ => false,
    };
    if let ["board", "press", page, cell] = parts[..] {
        let page = page_named(show, page)?;
        let index = cell.parse::<usize>().ok().filter(|index| *index >= 1)? - 1;
        let columns = usize::from(page.columns.max(1));
        let cell = Cell::new(u8::try_from(index % columns).ok()?, u8::try_from(index / columns).ok()?);
        let button = page.at(cell)?;
        let action = match (&button.content, released) {
            (ButtonContent::Action(button), false) => button.action.into(),
            (ButtonContent::Action(_), true) => return None,
            (_, false) => Action::StartCue(show.cue(button.cue_id()?)?.id),
            (_, true) => {
                let cue = show.cue(button.cue_id()?)?;
                cue.release_trigger.then_some(Action::ReleaseCue(cue.id))?
            }
        };
        return Some(Incoming::Action(action));
    }
    if released {
        return None;
    }
    // A fade over a time given in the address.
    let seconds = |text: &str| text.parse::<f64>().ok().filter(|secs| secs.is_finite() && *secs >= 0.0);
    match parts[..] {
        ["fade", time] => return control(Control::FadeAll { time: seconds(time)? }),
        ["cue", n, "fade", time] => return control(Control::FadeCue { cue: cue(n)?, time: seconds(time)? }),
        _ => {}
    }
    let action = match parts[..] {
        ["board", "fade"] => Action::FadeBoard,
        ["board", "stop"] => Action::StopBoard,
        ["board", "page", "next"] => Action::PageNext,
        ["board", "page", "previous" | "prev"] => Action::PagePrev,
        ["board", "page", page] => Action::OpenPage(page_named(show, page)?.id),
        ["go"] => Action::Go,
        ["go", n] => Action::GoCue(listed(n)?),
        // `hardStop` is QLab's name.
        ["stop" | "hardStop" | "hardstop"] => Action::StopAll,
        ["panic"] => Action::Panic,
        ["oops"] => Action::Oops,
        ["reset"] => Action::ResetShow,
        ["reset", "edits"] => return Some(Incoming::ResetEdits),
        ["fade"] => Action::FadeAll,
        ["pause"] => Action::PauseAll,
        ["resume"] => Action::ResumeAll,
        ["pausetoggle"] => Action::TogglePauseAll,
        ["playhead" | "select", "next"] => Action::PlayheadNext,
        ["playhead" | "select", "previous" | "prev"] => Action::PlayheadPrev,
        // `nextSequence` and `previousSequence` are QLab's names.
        ["playhead" | "select", "nextscene" | "nextSequence"] => Action::SceneNext,
        ["playhead" | "select", "previousscene" | "prevscene" | "previousSequence"] => Action::ScenePrev,
        ["playhead" | "select", "active"] => Action::PlayheadToRunning,
        ["playhead" | "select", n] => Action::SetPlayhead(listed(n)?),
        ["stopwatch", name, verb] => {
            let action = match verb {
                "start" => StopwatchAction::Start,
                "stop" => StopwatchAction::Stop,
                "reset" => StopwatchAction::Reset,
                "restart" => StopwatchAction::Restart,
                _ => return None,
            };
            return stopwatch_named(show, name)
                .map(|_| Incoming::Control(Control::Stopwatch { watch: name.into(), action }));
        }
        ["cue", n, verb @ ("start" | "go" | "playhead" | "select" | "restart")] => {
            let id = listed(n)?;
            match verb {
                "start" | "go" => Action::StartCue(id),
                "restart" => Action::RestartCue(id),
                _ => Action::SetPlayhead(id),
            }
        }
        ["cue", n, verb] => {
            let id = cue(n)?;
            match verb {
                "stop" | "hardStop" | "hardstop" => Action::StopCue(id),
                "fade" => Action::FadeCue(id),
                "pause" => Action::PauseCue(id),
                "resume" => Action::ResumeCue(id),
                "pausetoggle" => Action::TogglePauseCue(id),
                "exitloop" | "devamp" => Action::ExitLoopCue(id),
                "keep" => Action::KeepCue(id),
                "cancelfollow" => Action::CancelFollow(id),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Incoming::Action(action))
}

/// A soundboard page by its number, counted from 1, or else by its name in any case.
fn page_named<'a>(show: &'a Show, name: &str) -> Option<&'a BoardPage> {
    let numbered = name.parse::<usize>().ok().and_then(|number| show.soundboard.get(number.checked_sub(1)?));
    let lower = name.to_lowercase();
    numbered.or_else(|| show.soundboard.iter().find(|page| page.name.to_lowercase() == lower))
}

/// Receives OSC on a UDP port in its own thread; dropping it stops the thread.
pub struct OscListener {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl OscListener {
    pub fn start(port: u16, on_packet: impl FnMut(&[u8]) + Send + 'static) -> std::io::Result<Self> {
        Self::start_polling(port, LISTEN_POLL, on_packet)
    }

    /// `poll`: how often the thread looks whether it should stop, should the wake-up of `drop` not arrive.
    fn start_polling(
        port: u16,
        poll: Duration,
        mut on_packet: impl FnMut(&[u8]) + Send + 'static,
    ) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(("0.0.0.0", port))?;
        socket.set_read_timeout(Some(poll))?;
        let port = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new().name("jq-osc-in".into()).spawn(move || {
            let mut buf = vec![0; MAX_PACKET];
            while !flag.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    // Empty: the wake-up of `drop` (no OSC packet is).
                    Ok((0, _)) => {}
                    Ok((len, _)) => on_packet(&buf[..len]),
                    // The read timeout, or a Windows ICMP "port unreachable" echo.
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                                | std::io::ErrorKind::ConnectionReset
                        ) => {}
                    // A persistent error must not turn the loop into a busy spin.
                    Err(_) => std::thread::sleep(poll),
                }
            }
        })?;
        Ok(Self { stop, handle: Some(handle), port })
    }

    /// The port actually bound (useful when started on port 0).
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for OscListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread; should this not arrive, it looks after `LISTEN_POLL`.
        if let Ok(socket) = UdpSocket::bind("127.0.0.1:0") {
            let _ = socket.send_to(&[], ("127.0.0.1", self.port));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use jq_show::{Cue, CueKind, NetDevice, WaitCue};

    use super::*;

    fn show_with(numbers: &[&str]) -> Show {
        let mut show = Show::default();
        for n in numbers {
            let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
            cue.number = (*n).into();
            show.cues.push(cue);
        }
        show
    }

    #[test]
    fn a_listener_stops_at_once() {
        // Far longer than a busy machine needs, far shorter than waiting for the next look.
        let (poll, at_once) = (Duration::from_secs(300), Duration::from_secs(60));
        let listener = OscListener::start_polling(0, poll, |_| panic!("nothing was sent")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let began = Instant::now();
        drop(listener);
        assert!(began.elapsed() < at_once, "took {:?}", began.elapsed());
    }

    #[test]
    fn maps_incoming_addresses() {
        let show = show_with(&["1", "12.5"]);
        let id = show.cues[1].id;
        let action = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Action(a)) => Some(a),
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(action("/go", &[]), Some(Action::Go));
        assert_eq!(action("/go", &[OscType::Float(1.0)]), Some(Action::Go));
        assert_eq!(action("/go", &[OscType::Float(0.0)]), None, "button release");
        assert_eq!(action("/go", &[OscType::Int(0)]), None);
        assert_eq!(action("/stop", &[]), Some(Action::StopAll));
        assert_eq!(action("/panic", &[]), Some(Action::Panic));
        assert_eq!(action("/fade", &[]), Some(Action::FadeAll));
        assert_eq!(action("/pause", &[]), Some(Action::PauseAll));
        assert_eq!(action("/resume", &[]), Some(Action::ResumeAll));
        assert_eq!(action("/pausetoggle", &[]), Some(Action::TogglePauseAll));
        assert_eq!(action("/cue/12.5/pause", &[]), Some(Action::PauseCue(id)));
        assert_eq!(action("/cue/12.5/resume", &[]), Some(Action::ResumeCue(id)));
        assert_eq!(action("/cue/12.5/pausetoggle", &[]), Some(Action::TogglePauseCue(id)));
        assert_eq!(action("/playhead/next", &[]), Some(Action::PlayheadNext));
        assert_eq!(action("/playhead/previous", &[]), Some(Action::PlayheadPrev));
        assert_eq!(action("/cue/12.5/start", &[]), Some(Action::StartCue(id)));
        assert_eq!(action("/cue/12.5/stop", &[]), Some(Action::StopCue(id)));
        assert_eq!(action("/cue/12.5/playhead", &[]), Some(Action::SetPlayhead(id)));
        assert_eq!(action("/cue/99/start", &[]), None, "unknown cue");
        assert_eq!(action("/unknown", &[]), None);
        assert_eq!(action("/cue/12.5/restart", &[]), Some(Action::RestartCue(id)));
        assert_eq!(action("/cue/12.5/exitloop", &[]), Some(Action::ExitLoopCue(id)));
        assert_eq!(action("/select/next", &[]), Some(Action::PlayheadNext));
        assert_eq!(action("/select/previous", &[]), Some(Action::PlayheadPrev));
        assert_eq!(action("/select/12.5", &[]), Some(Action::SetPlayhead(id)));
        assert_eq!(action("/playhead/12.5", &[]), Some(Action::SetPlayhead(id)));
        assert_eq!(action("/playhead/nextscene", &[]), Some(Action::SceneNext));
        assert_eq!(action("/playhead/previousscene", &[]), Some(Action::ScenePrev));
        assert_eq!(action("/playhead/nextSequence", &[]), Some(Action::SceneNext), "QLab's name");
        assert_eq!(action("/select/previousSequence", &[]), Some(Action::ScenePrev));
        assert_eq!(action("/playhead/active", &[]), Some(Action::PlayheadToRunning));
        assert_eq!(action("/cue/12.5/keep", &[]), Some(Action::KeepCue(id)));
        assert_eq!(action("/hardStop", &[]), Some(Action::StopAll), "QLab's name");
        assert_eq!(action("/oops", &[]), Some(Action::Oops));
        assert_eq!(action("/reset", &[]), Some(Action::ResetShow));
        assert_eq!(action("/reset", &[OscType::Int(0)]), None, "button release");
        assert_eq!(incoming(&show, "/reset/edits", &[]), Some(Incoming::ResetEdits));
        assert_eq!(action("/cue/12.5/hardStop", &[]), Some(Action::StopCue(id)));
        assert_eq!(action("/cue/12.5/cancelfollow", &[]), Some(Action::CancelFollow(id)));
    }

    #[test]
    fn go_to_a_cue() {
        let show = show_with(&["1", "12.5"]);
        let id = show.cues[1].id;
        let action = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Action(a)) => Some(a),
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(action("/go/12.5", &[]), Some(Action::GoCue(id)));
        assert_eq!(action("/go/12.5", &[OscType::Int(0)]), None, "button release");
        assert_eq!(action("/go", &[OscType::String("12.5".into())]), Some(Action::GoCue(id)), "QLab's form");
        assert_eq!(action("/go", &[OscType::String("99".into())]), None, "unknown cue");
        assert_eq!(action("/go/99", &[]), None);
    }

    #[test]
    fn cues_in_groups_are_reached_by_what_acts_on_a_running_cue() {
        let mut show = show_with(&["1"]);
        let mut inner = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        inner.number = "1.1".into();
        let id = inner.id;
        let group = Cue::new(CueKind::Group(jq_show::GroupCue { cues: vec![inner], ..Default::default() }));
        show.cues.push(group);
        let action = |address: &str| match incoming(&show, address, &[]) {
            Some(Incoming::Action(a)) => Some(a),
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(action("/cue/1.1/stop"), Some(Action::StopCue(id)));
        assert_eq!(action("/cue/1.1/fade"), Some(Action::FadeCue(id)));
        assert_eq!(action("/cue/1.1/pausetoggle"), Some(Action::TogglePauseCue(id)));
        assert_eq!(action("/cue/1.1/exitloop"), Some(Action::ExitLoopCue(id)));
        for list_only in ["start", "go", "restart", "playhead", "select"] {
            assert_eq!(action(&format!("/cue/1.1/{list_only}")), None, "{list_only}: main list only");
        }
        assert_eq!(action("/select/1.1"), None);
        assert_eq!(action("/go/1.1"), None);
        assert_eq!(
            incoming(&show, "/cue/1.1/volume", &[OscType::Float(-3.0)]),
            Some(Incoming::Control(Control::Volume { cue: id, db: -3.0, fade: 0.0, relative: false }))
        );
    }

    #[test]
    fn maps_addresses_with_values() {
        let mut show = show_with(&["1", "12.5"]);
        show.stopwatches.push(jq_show::Stopwatch {
            id: "w1".into(),
            name: "Vorstellung".into(),
            countdown: None,
        });
        let id = show.cues[1].id;
        let control = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Control(c)) => Some(c),
            None => None,
            other => panic!("{other:?}"),
        };
        let (f, i) = (OscType::Float, OscType::Int);
        assert_eq!(
            control("/cue/12.5/volume", &[f(-6.0)]),
            Some(Control::Volume { cue: id, db: -6.0, fade: 0.0, relative: false })
        );
        assert_eq!(
            control("/cue/12.5/volume", &[i(0), f(2.5)]),
            Some(Control::Volume { cue: id, db: 0.0, fade: 2.5, relative: false }),
            "0 is a value here, not a release"
        );
        assert_eq!(
            control("/cue/12.5/volume/relative", &[i(-3)]),
            Some(Control::Volume { cue: id, db: -3.0, fade: 0.0, relative: true })
        );
        assert_eq!(control("/cue/12.5/volume", &[]), None, "no value");
        assert_eq!(control("/fade/2.5", &[]), Some(Control::FadeAll { time: 2.5 }));
        assert_eq!(control("/loadAt", &[f(90.0)]), Some(Control::LoadAt { cue: None, secs: 90.0 }));
        assert_eq!(control("/startAt", &[i(5)]), Some(Control::StartAt { cue: None, secs: 5.0 }));
        assert_eq!(control("/loadAt", &[f(-1.0)]), None, "no time before the GO");
        assert_eq!(
            control("/cue/12.5/loadAt", &[f(1.5)]),
            Some(Control::LoadAt { cue: Some(id), secs: 1.5 })
        );
        assert_eq!(
            control("/cue/12.5/startAt", &[f(1.5)]),
            Some(Control::StartAt { cue: Some(id), secs: 1.5 })
        );
        assert_eq!(control("/fade/0", &[i(1)]), Some(Control::FadeAll { time: 0.0 }), "a press");
        assert_eq!(control("/fade/3", &[i(0)]), None, "a release");
        assert_eq!(control("/fade/-1", &[]), None);
        assert_eq!(control("/fade/soon", &[]), None);
        assert_eq!(control("/cue/12.5/fade/4", &[]), Some(Control::FadeCue { cue: id, time: 4.0 }));
        assert_eq!(
            control("/cue/12.5/pan", &[f(0.0), f(1.0)]),
            Some(Control::Pan { cue: id, pan: 0.0, fade: 1.0, relative: false })
        );
        assert_eq!(
            control("/cue/12.5/position", &[f(30.0)]),
            Some(Control::Position { cue: id, to: PositionTo::Absolute { secs: 30.0 } })
        );
        assert_eq!(
            control("/cue/12.5/position/relative", &[f(-5.0)]),
            Some(Control::Position { cue: id, to: PositionTo::Relative { secs: -5.0 } })
        );
        assert_eq!(
            control("/cue/12.5/mark", &[i(2)]),
            Some(Control::Position { cue: id, to: PositionTo::Mark { index: 2 } })
        );
        assert_eq!(control("/cue/12.5/mark", &[i(0)]), None);
        assert_eq!(control("/cue/12.5/reset", &[]), Some(Control::Reset { cue: id, fade: 0.0 }));
        assert_eq!(control("/cue/12.5/reset", &[f(2.0)]), Some(Control::Reset { cue: id, fade: 2.0 }));
        assert_eq!(
            control("/cue/12.5/rate", &[i(80)]),
            Some(Control::Rate { cue: id, rate: Some(80.0), transpose: None, relative: false, fade: 0.0 })
        );
        assert_eq!(
            control("/cue/12.5/rate/relative", &[f(-10.0), f(2.0)]),
            Some(Control::Rate { cue: id, rate: Some(-10.0), transpose: None, relative: true, fade: 2.0 })
        );
        assert_eq!(
            control("/cue/12.5/transpose", &[i(0), i(1)]),
            Some(Control::Rate { cue: id, rate: None, transpose: Some(0.0), relative: false, fade: 1.0 }),
            "0 is a value here"
        );
        assert_eq!(control("/cue/12.5/rate", &[]), None, "no value");
        assert_eq!(control("/cue/99/rate", &[f(80.0)]), None, "unknown cue");
        assert_eq!(
            control("/stopwatch/vorstellung/start", &[]),
            Some(Control::Stopwatch { watch: "vorstellung".into(), action: StopwatchAction::Start })
        );
        assert_eq!(control("/stopwatch/w1/restart", &[f(0.0)]), None, "button release");
        assert_eq!(control("/stopwatch/pause/start", &[]), None, "unknown stopwatch");
        assert_eq!(control("/cue/99/volume", &[f(-6.0)]), None, "unknown cue");
    }

    #[test]
    fn encodes_and_decodes_messages() {
        let message = OscMessage {
            address: "/pb/1/go".into(),
            args: vec![OscArg::Int(1), OscArg::Float(0.5), OscArg::String("x".into())],
        };
        let packet = encode(&message).unwrap();
        let decoded = decode(&packet);
        assert_eq!(
            decoded,
            [(
                "/pb/1/go".to_string(),
                vec![OscType::Int(1), OscType::Float(0.5), OscType::String("x".into())]
            )]
        );
        assert!(encode(&OscMessage { address: "pb".into(), args: vec![] }).is_err());
        assert!(decode(b"not osc").is_empty());
    }

    #[test]
    fn packets_nested_too_deep_are_dropped() {
        let go = encode(&OscMessage { address: "/go".into(), args: vec![] }).unwrap();
        let bundled = |levels: usize| {
            (0..levels).fold(go.clone(), |inner, _| {
                let head = [b"#bundle\0".as_slice(), &[0; 8], &(inner.len() as u32).to_be_bytes()];
                [head.concat(), inner].concat()
            })
        };
        assert_eq!(decode(&bundled(20)).len(), 1);
        assert!(decode(&bundled(3200)).is_empty(), "as deep as a datagram can be");
        let arrays = |levels: usize| {
            let tags = [b"/go\0,".as_slice(), &vec![b'['; levels], &vec![b']'; levels]].concat();
            [tags, vec![0; 4]].concat()
        };
        assert_eq!(decode(&arrays(20)).len(), 1);
        assert!(decode(&arrays(30_000)).is_empty());
    }

    #[test]
    fn soundboard_addresses_press_buttons_and_turn_pages() {
        let mut show = show_with(&["1"]);
        let listed = show.cues[0].id;
        let mut held = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        held.release_trigger = true;
        let held_id = held.id;
        let mut stings = BoardPage::new("Stings".into());
        stings.buttons = vec![
            jq_show::BoardButton::own(Cell::new(0, 0), held),
            jq_show::BoardButton::link(Cell::new(1, 1), listed),
            jq_show::BoardButton::action(Cell::new(2, 0), jq_show::BoardAction::Go),
        ];
        let beds = BoardPage::new("Beds".into());
        let (stings_id, beds_id) = (stings.id, beds.id);
        show.soundboard = vec![stings, beds];
        let action = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Action(a)) => Some(a),
            None => None,
            other => panic!("{other:?}"),
        };
        let (on, off) = ([OscType::Int(1)], [OscType::Int(0)]);
        assert_eq!(action("/board/press/1/1", &[]), Some(Action::StartCue(held_id)));
        assert_eq!(action("/board/press/stings/1", &on), Some(Action::StartCue(held_id)));
        assert_eq!(action("/board/press/1/1", &off), Some(Action::ReleaseCue(held_id)));
        assert_eq!(action("/board/press/1/7", &on), Some(Action::StartCue(listed)), "row by row, 5 columns");
        assert_eq!(action("/board/press/1/7", &off), None, "the cue has no release trigger");
        assert_eq!(action("/board/press/1/2", &on), None, "an empty cell");
        assert_eq!(action("/board/press/1/3", &on), Some(Action::Go), "an action button");
        assert_eq!(action("/board/press/1/3", &off), None);
        assert_eq!(action("/board/press/1/0", &on), None, "cells count from 1");
        assert_eq!(action("/board/press/3/1", &on), None, "no such page");
        assert_eq!(action("/board/fade", &[]), Some(Action::FadeBoard));
        assert_eq!(action("/board/stop", &[]), Some(Action::StopBoard));
        assert_eq!(action("/board/fade", &off), None, "button release");
        assert_eq!(action("/board/page/next", &[]), Some(Action::PageNext));
        assert_eq!(action("/board/page/previous", &[]), Some(Action::PagePrev));
        assert_eq!(action("/board/page/2", &[]), Some(Action::OpenPage(beds_id)));
        assert_eq!(action("/board/page/BEDS", &[]), Some(Action::OpenPage(beds_id)));
        assert_eq!(action("/board/page/stings", &on), Some(Action::OpenPage(stings_id)));
        assert_eq!(action("/board/page/stings", &off), None);
        assert_eq!(action("/board/page/9", &[]), None);
    }

    #[test]
    fn a_stopwatch_is_found_by_its_name_in_any_case() {
        let mut show = Show::default();
        let watch = jq_show::Stopwatch { id: "w1".into(), name: "Öffnung".into(), countdown: None };
        show.stopwatches.push(watch);
        assert!(incoming(&show, "/stopwatch/öffnung/start", &[]).is_some());
        assert!(incoming(&show, "/stopwatch/w1/start", &[]).is_some());
        assert!(incoming(&show, "/stopwatch/W2/start", &[]).is_none());
    }

    #[test]
    fn device_target_prefers_the_local_override() {
        let mut show = Show::default();
        show.devices.push(NetDevice {
            id: "lx".into(),
            name: "Licht".into(),
            host: "10.0.0.5".into(),
            port: 8000,
            template: None,
        });
        show.devices.push(NetDevice {
            id: "v6".into(),
            name: "V6".into(),
            host: "::1".into(),
            port: 9000,
            template: None,
        });
        let mut settings = LocalSettings::default();
        assert_eq!(device_target(&show, &settings, "lx").as_deref(), Some("10.0.0.5:8000"));
        assert_eq!(device_target(&show, &settings, "v6").as_deref(), Some("[::1]:9000"));
        assert_eq!(device_target(&show, &settings, "nope"), None);
        settings.osc_hosts.insert("lx".into(), "192.168.1.20:8000".into());
        assert_eq!(device_target(&show, &settings, "lx").as_deref(), Some("192.168.1.20:8000"));
    }

    #[test]
    fn udp_round_trip_through_the_listener() {
        let (tx, rx) = mpsc::channel();
        let listener = OscListener::start(0, move |p| tx.send(p.to_vec()).unwrap()).unwrap();
        let out = UdpOut::new().unwrap();
        let packet = encode(&OscMessage { address: "/go".into(), args: vec![] }).unwrap();
        out.send(&format!("127.0.0.1:{}", listener.port()), &packet).unwrap();
        let received = rx.recv_timeout(Duration::from_secs(60)).expect("packet arrives");
        assert_eq!(received, packet);
        // By name: looked up off the show thread, then sent from there.
        out.send(&format!("localhost:{}", listener.port()), &packet).unwrap();
        let received = rx.recv_timeout(Duration::from_secs(60)).expect("packet arrives by name");
        assert_eq!(decode(&received)[0].0, "/go");
        drop(listener);
    }
}
