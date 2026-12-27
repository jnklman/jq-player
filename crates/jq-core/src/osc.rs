//! OSC over UDP: sending OSC cues and turning incoming messages into the
//! same actions as keyboard and MIDI (`/go`, `/cue/{Q#}/start`, …).

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jq_i18n::Detail;
use jq_show::{
    BoardPage, Cell, Cue, CueId, EffectRef, EffectValue, OscArg, OscMessage, PositionTo, Show,
    StopwatchAction,
};
use rosc::{OscPacket, OscType};

use crate::busses::bus_named;
use crate::effects::typed::{self, EffectPart};
use crate::runner::{Action, Control, EffectTo, press_of, stopwatch_named};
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

/// A message held up this long by the lookup of its target is not sent any more: it would come as a surprise.
const LATE: Duration = Duration::from_secs(5);

/// Host name → address (or why there is none), and when it was looked up.
type Lookups = Mutex<HashMap<String, (Result<SocketAddr, Detail>, Instant)>>;

/// Sends from one unbound UDP socket; never waits for the network. Host
/// names are looked up on a thread of their own, as a lookup can take
/// seconds; messages to a name not looked up yet are sent from there, so a
/// failed lookup is reported by the next message to that name.
pub struct UdpOut {
    socket: Arc<OwnSocket>,
    lookups: Arc<Lookups>,
    /// Messages handed to the lookup thread and not sent yet; while there
    /// are any, the next ones queue behind them, keeping their order.
    queued: Arc<AtomicUsize>,
    resolver: Sender<(String, Vec<u8>, Instant)>,
}

/// The local ports this program sends OSC from, by which [`OscListener`] knows what comes from itself.
static OWN_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

/// A socket to send from, noted in [`OWN_PORTS`] while it is there.
struct OwnSocket {
    socket: UdpSocket,
    port: u16,
}

impl OwnSocket {
    fn new(socket: UdpSocket) -> std::io::Result<Self> {
        let port = socket.local_addr()?.port();
        OWN_PORTS.lock().unwrap_or_else(PoisonError::into_inner).push(port);
        Ok(Self { socket, port })
    }
}

impl Drop for OwnSocket {
    fn drop(&mut self) {
        let mut ports = OWN_PORTS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = ports.iter().position(|port| *port == self.port) {
            ports.swap_remove(i);
        }
    }
}

/// Whether a packet from `sender` was sent by this program: from a port of ours, on this computer.
fn is_own(sender: SocketAddr) -> bool {
    OWN_PORTS.lock().unwrap_or_else(PoisonError::into_inner).contains(&sender.port())
        // Only an address of this computer can be bound.
        && (sender.ip().is_loopback() || UdpSocket::bind((sender.ip(), 0)).is_ok())
}

impl UdpOut {
    pub fn new() -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        // Some desks listen on the broadcast address.
        socket.set_broadcast(true)?;
        let socket = Arc::new(OwnSocket::new(socket)?);
        let lookups = Arc::new(Lookups::default());
        let queued = Arc::new(AtomicUsize::new(0));
        let (resolver, requests) = mpsc::channel::<(String, Vec<u8>, Instant)>();
        let (out, cache, waiting) = (socket.clone(), lookups.clone(), queued.clone());
        std::thread::Builder::new().name("jq-osc-out".into()).spawn(move || {
            for (target, packet, asked) in requests {
                let addr = lookup(&cache, &target, Instant::now()).unwrap_or_else(|| {
                    let found = resolve(&target);
                    note_lookup(&cache, target, found, Instant::now())
                });
                if let Ok(addr) = addr
                    && asked.elapsed() < LATE
                {
                    let _ = out.socket.send_to(&packet, addr);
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
            self.socket
                .socket
                .send_to(packet, addr)
                .map(|_| ())
                .map_err(|e| Detail::text(format!("{target}: {e}")))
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
        self.resolver.send((target.to_owned(), packet.to_vec(), Instant::now())).map_err(|_| {
            self.queued.fetch_sub(1, Ordering::AcqRel);
            Detail::OscSenderStopped { target: target.to_owned() }
        })
    }
}

/// Notes what was `found` for `target` and gives what counts: an address that was found before stays if none is now.
fn note_lookup(
    lookups: &Lookups,
    target: String,
    found: Result<SocketAddr, Detail>,
    now: Instant,
) -> Result<SocketAddr, Detail> {
    let mut lookups = lookups.lock().unwrap_or_else(PoisonError::into_inner);
    let found = match lookups.get(&target) {
        Some((Ok(before), _)) if found.is_err() => Ok(*before),
        _ => found,
    };
    lookups.insert(target, (found.clone(), now));
    found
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

/// An argument as it is sent.
fn osc_type(arg: OscArg) -> OscType {
    match arg {
        OscArg::Int(int) => OscType::Int(int),
        OscArg::Float(float) => OscType::Float(float),
        OscArg::String(text) => OscType::String(text),
    }
}

pub fn encode(message: &OscMessage) -> Result<Vec<u8>, Detail> {
    if !message.address.starts_with('/') {
        return Err(Detail::OscAddressSlash { address: message.address.clone() });
    }
    let args = message.args.iter().cloned().map(osc_type).collect();
    let packet = OscPacket::Message(rosc::OscMessage { addr: message.address.clone(), args });
    rosc::encoder::encode(&packet).map_err(|e| Detail::OscEncodeFailed { error: e.to_string() })
}

/// `host:port` of a show device, with this machine's override from
/// `local.settings`. `None` if the show has no such device.
pub(crate) fn device_target(show: &Show, settings: &LocalSettings, device: &str) -> Option<String> {
    if let Some(target) = settings.osc_hosts.get(device) {
        return Some(target.clone());
    }
    let d = show.device(device)?;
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
pub fn decode(packet: &[u8]) -> Vec<Message> {
    fn flatten(packet: OscPacket, out: &mut Vec<Message>) {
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

/// An incoming message: its address and arguments.
pub type Message = (String, Vec<OscType>);

/// The messages of a packet of plain text, one a line: the address, then the arguments as [`typed_args`]
/// reads them. Lines that do not begin with an address are left out.
pub fn decode_text(packet: &[u8]) -> Vec<Message> {
    let Ok(text) = std::str::from_utf8(packet) else { return Vec::new() };
    // Some tools end their text with a NUL.
    let lines = text.split(['\n', '\r', '\0']).map(str::trim).filter(|line| line.starts_with('/'));
    lines
        .map(|line| {
            let (address, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            (address.to_owned(), typed_args(args).into_iter().map(osc_type).collect())
        })
        .collect()
}

/// The number a word is: a whole one an integer, any other a float, with a point or a comma (`0,5`) and perhaps an
/// exponent (`1e3`). One beyond what its type holds is the largest float: infinity could not be saved.
fn typed_number(word: &str) -> Option<OscArg> {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    // Not the words "inf" and "nan", which parse as numbers too.
    if !digits.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | ',')) {
        return None;
    }
    if let Ok(int) = word.parse() {
        return Some(OscArg::Int(int));
    }
    let number = word.replacen(',', ".", 1).parse::<f64>().ok()?;
    Some(OscArg::Float((number as f32).clamp(f32::MIN, f32::MAX)))
}

/// OSC arguments as they are typed, in the inspector and in a message of plain text ([`decode_text`]), with spaces
/// between them: numbers (also `0,5` and `1e3`), anything else text, as is all in double quotes, where `\"` is a quote
/// and `\\` a backslash. Quotes left open reach to the end.
pub fn typed_args(text: &str) -> Vec<OscArg> {
    let mut args = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        if let Some(quoted) = rest.strip_prefix('"') {
            let (mut text, mut chars) = (String::new(), quoted.chars());
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => text.extend(chars.next()),
                    c => text.push(c),
                }
            }
            args.push(OscArg::String(text));
            rest = chars.as_str().trim_start();
        } else {
            let (word, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            args.push(typed_number(word).unwrap_or_else(|| OscArg::String(word.to_owned())));
            rest = after.trim_start();
        }
    }
    args
}

/// The arguments as they are typed, so that [`typed_args`] reads them back.
pub fn args_text(args: &[OscArg]) -> String {
    let text = |arg: &OscArg| match arg {
        OscArg::Int(int) => int.to_string(),
        // Always with a decimal point.
        OscArg::Float(float) => {
            let text = float.to_string();
            if text.contains('.') { text } else { format!("{text}.0") }
        }
        OscArg::String(text) => {
            let plain = !text.is_empty()
                && !text.contains(|c: char| c.is_whitespace() || c == '"')
                && typed_number(text).is_none();
            if plain {
                text.clone()
            } else {
                format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
            }
        }
    };
    args.iter().map(text).collect::<Vec<_>>().join(" ")
}

/// What becomes of a cue's flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlagTo {
    /// Flagged, with the note it has.
    On,
    Off,
    /// The other way round.
    Toggle,
    /// Flagged, with this note (may be empty).
    Note(String),
}

/// What an incoming message asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Action(Action),
    Control(Control),
    /// Brings back the show as last saved (unsaved edits undone, as one undo step), then [`Action::ResetShow`].
    ResetEdits,
    /// Of two computers with the same show, this one takes over.
    TakeOver,
    /// Arms or disarms a cue; `None`: the other way round. Changes the show.
    Arm(CueId, Option<bool>),
    /// Flags a cue or takes its flag off. Changes the show, but as a note for use during it also in show mode.
    Flag(CueId, FlagTo),
    /// A soundboard button that starts a cue is pressed, named as in the address: [`Action::StartCue`], and what is held
    /// until [`Incoming::LetGo`] of it.
    Press(String, CueId),
    /// A soundboard button is let go of, whatever it was for.
    LetGo(String),
    /// The message names the selected cues, which only the UI knows: it is read again with [`Named::selected`].
    OnSelected,
}

/// The cues that the names in an address (`/cue/playhead/…`, `/cue/running/…`, `/cue/selected/…`) mean at the moment.
pub struct Named<'a> {
    pub playhead: Option<CueId>,
    /// The running cues in no group; only asked for if a message names them.
    pub active: &'a dyn Fn() -> Vec<CueId>,
    /// `None`: not known here.
    pub selected: Option<&'a [CueId]>,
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

/// A level argument in dB; the text `-inf` is silence.
fn decibels(arg: Option<&OscType>) -> Option<f64> {
    match arg? {
        OscType::String(text) if text.trim().to_lowercase().starts_with("-inf") => Some(f64::NEG_INFINITY),
        arg => number(Some(arg)),
    }
}

/// Whether the first argument is a button's release (0 or false).
fn is_release(args: &[OscType]) -> bool {
    matches!(args.first(), Some(OscType::Bool(false))) || number(args.first()) == Some(0.0)
}

/// An on/off argument: a bool, or a number that is 0 for off.
fn flag(arg: Option<&OscType>) -> Option<bool> {
    match arg? {
        OscType::Bool(on) => Some(*on),
        arg => number(Some(arg)).map(|number| number != 0.0),
    }
}

/// Seconds given in an address.
fn seconds(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|secs| secs.is_finite() && *secs >= 0.0)
}

/// What `loadAt secs` and `startAt secs` do to `cue` (`None`: the one at the playhead): as if its GO had been that many
/// seconds ago.
fn load_or_start(verb: &str, cue: Option<CueId>, args: &[OscType]) -> Option<Control> {
    let secs = number(args.first()).filter(|secs| *secs >= 0.0)?;
    match verb {
        "loadat" => Some(Control::LoadAt { cue, secs }),
        "startat" => Some(Control::StartAt { cue, secs }),
        _ => None,
    }
}

/// Maps an incoming message to actions and controls, several if it addresses several cues:
/// `/go`, `/go/{Q#}` and `/go "Q#"` (playhead to the cue, then GO), `/stop` (also `/hardStop`), `/panic`, `/fade`,
/// `/fade/{secs}` (over that time), `/oops`, `/reset` (stop, playhead to the top), `/reset/edits` (also unsaved
/// edits undone), `/pause`, `/resume`, `/pausetoggle` (also `/togglePause`, `/pause/toggle`),
/// `/playhead/next|previous|nextscene|previousscene|running|{Q#}`, `/select/…` and `/playbackPosition/…` (the same),
/// `/playheadID/{id}`, `/preview/stop`, `/loadAt secs` and `/startAt secs` (the cue at the playhead),
/// `/stopwatch/{name}/start|stop|reset|restart`, what `on_bus` lists for `/bus/{name}/…`,
/// `/board/press/{page}/{cell}`, `/board/fade`, `/board/stop`, `/board/page/next|previous|{page}`, and what
/// `on_cue` lists for `/cue/{Q#}/…` and `/cue_id/{id}/…`. For addresses
/// without a value a first argument of 0 is a button release and is ignored, so a desk button does not fire twice; a
/// soundboard button takes it as its release. QLab's `/workspace/{id}` before an address is skipped. Upper and lower
/// case do not count anywhere in an address.
///
/// `{Q#}` is a cue's number in upper or lower case, `selected`, `playhead` (also `playbackPosition`) or `running`, or
/// a pattern with `*`, `?` and `[…]` (see `is_like`). What starts a cue (start, go, restart, loadAt, startAt) finds
/// it in the main list, but `selected` starts and restarts wherever it is; what acts on a cue that runs (stops,
/// fades, pauses, loops, levels, position …) finds it inside groups too, and so does what puts the playhead on it
/// (playhead, select), which then stands on the group in the list. What can only be done with one cue (go, playhead,
/// select, loadAt, startAt, preview) takes the first.
pub fn incoming(show: &Show, named: &Named, address: &str, args: &[OscType]) -> Vec<Incoming> {
    let mut parts: Vec<&str> = address.trim_matches('/').split('/').collect();
    if parts.len() > 2 && parts[0].eq_ignore_ascii_case("workspace") {
        parts.drain(..2);
    }
    // `/go "Q#"`: QLab's form of `/go/{Q#}`, the number as a string (a number argument is a button's press or release).
    let args = match (&parts[..], args) {
        ([go], [OscType::String(number), rest @ ..]) if go.eq_ignore_ascii_case("go") => {
            parts.push(number.trim());
            rest
        }
        _ => args,
    };
    // The same in lower case, for all but names.
    let words: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let names_selected = matches!(
        words[..],
        ["cue", "selected", _, ..] | ["go" | "playhead" | "select" | "playbackposition", "selected"]
    );
    if names_selected && named.selected.is_none() {
        return vec![Incoming::OnSelected];
    }
    let (by_id, verb) = match &words[..] {
        ["cue", _, verb @ ..] if !verb.is_empty() => (false, verb),
        ["cue_id", _, verb @ ..] if !verb.is_empty() => (true, verb),
        _ => return on_show(show, named, &words, &parts, args).into_iter().collect(),
    };
    let name = parts[1];
    let listed = match verb[0] {
        // As the keys do with the selected cues.
        "start" | "restart" => by_id || words[1] != "selected",
        verb => matches!(verb, "go" | "loadat" | "startat"),
    };
    let mut cues = if by_id { cue_by_id(show, name, listed) } else { cues_named(show, named, name, listed) };
    if matches!(verb[0], "go" | "playhead" | "select" | "loadat" | "startat" | "preview") {
        cues.truncate(1);
    }
    cues.into_iter().filter_map(|cue| on_cue(cue, verb, args)).collect()
}

/// The cue with the id `id`, as text in either case; `listed`: only one of the main list.
fn cue_by_id(show: &Show, id: &str, listed: bool) -> Vec<CueId> {
    let is_it = |cue: &CueId| cue.0.to_string().eq_ignore_ascii_case(id);
    let found = show.all().into_iter().map(|cue| cue.id).find(is_it);
    found.filter(|cue| !listed || show.index_of(*cue).is_some()).into_iter().collect()
}

/// The cues `name` in an address means, see [`incoming`]; `listed`: only those of the main list. Of a group and cues
/// inside it only the group, as what is done to it is done to them.
pub(crate) fn cues_named(show: &Show, named: &Named, name: &str, listed: bool) -> Vec<CueId> {
    let mut cues = match name.to_lowercase().as_str() {
        "" => return Vec::new(),
        "selected" => named.selected.unwrap_or_default().to_vec(),
        "playhead" | "playbackposition" => named.playhead.into_iter().collect(),
        "running" => (named.active)(),
        _ => return cues_numbered(show, name, listed),
    };
    cues.retain(|cue| !listed || show.index_of(*cue).is_some());
    cues
}

/// Whether two names, or numbers of cues, are the same for whoever types or sends one: upper and lower case do not
/// count, nor do spaces around them.
pub(crate) fn same_name(one: &str, other: &str) -> bool {
    let (one, other) = (one.trim(), other.trim());
    one == other || one.to_lowercase() == other.to_lowercase()
}

/// The first of `cues` with that number: written just so, or else in upper or lower case. Scene markers have none: what
/// a file holds there does not count.
pub(crate) fn numbered<'a>(cues: impl Iterator<Item = &'a Cue> + Clone, number: &str) -> Option<&'a Cue> {
    let number = number.trim();
    if number.is_empty() {
        return None;
    }
    let cues = cues.filter(|cue| !cue.is_scene());
    let exact = cues.clone().find(|cue| cue.number.trim() == number);
    exact.or_else(|| cues.into_iter().find(|cue| same_name(&cue.number, number)))
}

/// The cue with that number, wherever a number is given ("Go to", OSC, MSC, commands): in the main list, or else inside
/// its groups.
pub fn cue_numbered<'a>(show: &'a Show, number: &str) -> Option<&'a Cue> {
    numbered(show.cues.iter(), number).or_else(|| numbered(show.all().into_iter(), number))
}

/// The cue with that number ([`cue_numbered`]), or else those whose number fits it as a pattern. `listed`: only of the
/// main list.
pub(crate) fn cues_numbered(show: &Show, number: &str, listed: bool) -> Vec<CueId> {
    // A number may hold the signs of a pattern itself.
    let one = if listed { numbered(show.cues.iter(), number) } else { cue_numbered(show, number) };
    if let Some(cue) = one {
        return vec![cue.id];
    }
    let all = if listed { show.cues.iter().collect() } else { show.all() };
    if !number.contains(['*', '?', '[']) {
        return Vec::new();
    }
    let pattern = Like::parse(&number.to_lowercase());
    let mut inside = HashSet::new();
    let mut like = Vec::new();
    for cue in all {
        if inside.contains(&cue.id) || cue.is_scene() || !is_like(&pattern, &cue.number.to_lowercase()) {
            continue;
        }
        inside.extend(cue.descendants());
        like.push(cue.id);
    }
    like
}

/// A part of a pattern for cue numbers.
#[derive(Debug, PartialEq)]
enum Like {
    /// `*`: any characters, also none.
    Any,
    /// `?`: one character.
    One,
    /// `[a-c5]`, or `[!a-c5]` for any other: one character in one of the ranges.
    In {
        ranges: Vec<(char, char)>,
        other: bool,
    },
    Char(char),
}

impl Like {
    fn parse(pattern: &str) -> Vec<Self> {
        let mut parts = Vec::new();
        let mut rest = pattern;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            parts.push(match c {
                '*' => Self::Any,
                '?' => Self::One,
                '[' => match rest.split_once(']') {
                    Some((inner, after)) => {
                        rest = after;
                        Self::one_in(inner)
                    }
                    None => Self::Char(c),
                },
                c => Self::Char(c),
            });
        }
        parts
    }

    /// What stands between the brackets.
    fn one_in(inner: &str) -> Self {
        let other = inner.starts_with('!');
        let chars: Vec<char> = inner.chars().skip(usize::from(other)).collect();
        let mut rest = &chars[..];
        let mut ranges = Vec::new();
        loop {
            rest = match rest {
                [from, '-', to, rest @ ..] => {
                    ranges.push((*from.min(to), *from.max(to)));
                    rest
                }
                [c, rest @ ..] => {
                    ranges.push((*c, *c));
                    rest
                }
                [] => return Self::In { ranges, other },
            };
        }
    }

    fn takes(&self, c: char) -> bool {
        match self {
            Self::Any | Self::One => true,
            Self::In { ranges, other } => {
                ranges.iter().any(|(from, to)| (*from..=*to).contains(&c)) != *other
            }
            Self::Char(own) => *own == c,
        }
    }
}

/// Whether `pattern` fits the whole `text`. `*` alone fits a cue without a number too. Never tries more than every
/// part at every character, whatever is sent.
fn is_like(pattern: &[Like], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let (mut part, mut at) = (0, 0);
    // The last `*` and where what follows it was last tried.
    let mut star: Option<(usize, usize)> = None;
    while at < text.len() {
        match pattern.get(part) {
            Some(Like::Any) => {
                star = Some((part, at));
                part += 1;
            }
            Some(one) if one.takes(text[at]) => {
                part += 1;
                at += 1;
            }
            _ => {
                let Some((any, tried)) = star else { return false };
                star = Some((any, tried + 1));
                (part, at) = (any + 1, tried + 1);
            }
        }
    }
    pattern[part..].iter().all(|part| *part == Like::Any)
}

/// What an address `/cue/{Q#}/…` does to one cue; `verb` is the rest of it in lower case: `start`, `go` (playhead to
/// it, then GO), `stop` (also `hardStop`), `fade`, `fade/{secs}`, `playhead` (also `select`), `pause`, `resume`, `pausetoggle` (also
/// `togglePause`, `pause/toggle`), `restart`, `exitloop`, `nextitem`, `jumpend`, `keep`, `cancelfollow`, `preview`,
/// `loadAt secs`, `startAt secs`, `position secs`, `mark n`, `reset [secs]`, `volume dB [secs]`, `pan -1…1 [secs]`,
/// `rate percent [secs]`, `transpose semitones [secs]` (also `pitch`), `armed 0|1`, `armed/toggle`, `flag 0|1`,
/// `flag "note"` (also `flagged`), `flag/toggle`, its effects (see `on_effect`), and QLab's `level` (see
/// [`main_level`]).
///
/// Volume, pan, rate, transpose, position and the values of effects also take steps: `…/+ step` (also `…/relative
/// step`), `…/- step`, and `…/+/{step}` for a button, whose release is ignored. QLab's `/live` at the end is skipped:
/// every change is live.
pub(crate) fn on_cue(cue: CueId, verb: &[&str], args: &[OscType]) -> Option<Incoming> {
    let verb = match verb {
        [rest @ .., "live"] if !rest.is_empty() => rest,
        all => all,
    };
    match verb {
        ["armed"] => return Some(Incoming::Arm(cue, Some(flag(args.first())?))),
        ["armed", "toggle"] => return (!is_release(args)).then_some(Incoming::Arm(cue, None)),
        // `flagged` is QLab's name.
        ["flag" | "flagged"] => {
            let to = match args.first() {
                Some(OscType::String(note)) => FlagTo::Note(note.clone()),
                arg if flag(arg)? => FlagTo::On,
                _ => FlagTo::Off,
            };
            return Some(Incoming::Flag(cue, to));
        }
        ["flag" | "flagged", "toggle"] => {
            return (!is_release(args)).then_some(Incoming::Flag(cue, FlagTo::Toggle));
        }
        _ => {}
    }
    if let Some(control) = with_value(cue, verb, args) {
        return Some(Incoming::Control(control));
    }
    if is_release(args) {
        return None;
    }
    Some(Incoming::Action(match verb {
        ["fade", time] => return Some(Incoming::Control(Control::FadeCue { cue, time: seconds(time)? })),
        ["start"] => Action::StartCue(cue),
        ["go"] => Action::GoCue(cue),
        ["restart"] => Action::RestartCue(cue),
        ["playhead" | "select"] => Action::SetPlayhead(cue),
        ["stop" | "hardstop"] => Action::StopCue(cue),
        ["fade"] => Action::FadeCue(cue),
        ["pause"] => Action::PauseCue(cue),
        ["resume"] => Action::ResumeCue(cue),
        ["pausetoggle" | "togglepause"] | ["pause", "toggle"] => Action::TogglePauseCue(cue),
        ["exitloop" | "devamp"] => Action::ExitLoopCue(cue),
        ["nextitem"] => Action::NextItem(cue),
        ["jumpend"] => Action::JumpEnd(cue),
        ["keep"] => Action::KeepCue(cue),
        ["cancelfollow"] => Action::CancelFollow(cue),
        ["preview"] => Action::Preview(cue),
        _ => return None,
    }))
}

/// The control of an address that carries a value, where 0 is one.
fn with_value(cue: CueId, verb: &[&str], args: &[OscType]) -> Option<Control> {
    let value = number(args.first());
    match verb {
        [verb @ ("loadat" | "startat")] => return load_or_start(verb, Some(cue), args),
        ["mark"] => {
            let index = value.filter(|v| *v >= 1.0)? as usize;
            return Some(Control::Position { cue, to: PositionTo::Mark { index } });
        }
        ["reset"] => return Some(Control::Reset { cue, fade: value.unwrap_or(0.0).max(0.0) }),
        _ => {}
    }
    if let Some((effect, to, fade)) = on_effect(verb, args) {
        return Some(Control::CueEffect { cue, effect, to, fade });
    }
    let (property, how, args) = match verb {
        ["level" | "sliderlevel", ..] => {
            let (how, args) = main_level(verb, args)?;
            ("volume", how, args)
        }
        [property, how @ ..] => (*property, how, args),
        [] => return None,
    };
    let (value, relative, fade) = value_or_step(property == "volume", how, args)?;
    Some(match property {
        "volume" => Control::Volume { cue, db: value, fade, relative },
        "pan" => Control::Pan { cue, pan: value, fade, relative },
        "rate" => Control::Rate { cue, rate: Some(value), transpose: None, relative, fade },
        "transpose" | "pitch" => Control::Rate { cue, rate: None, transpose: Some(value), relative, fade },
        "position" if relative => Control::Position { cue, to: PositionTo::Relative { secs: value } },
        "position" => Control::Position { cue, to: PositionTo::Absolute { secs: value } },
        _ => return None,
    })
}

/// What an address does to an effect, given from the effect's kind on: `reverb 0|1 [secs]`, `reverb/toggle` and its
/// values, `reverb/wet percent [secs]`, `eq/band/2/gain dB [secs]`, the second reverb as `reverb/2/…`. Dry, wet and feedback
/// are in percent, times in seconds; a gate's range can be `-inf`.
fn on_effect(verb: &[&str], args: &[OscType]) -> Option<(EffectRef, EffectTo, f64)> {
    let (effect, part, how) = typed::addressed(verb)?;
    Some(match (part, how) {
        (EffectPart::Whole, []) => {
            let fade = number(args.get(1)).unwrap_or(0.0).max(0.0);
            (effect, EffectTo::On(Some(flag(args.first())?)), fade)
        }
        (EffectPart::Whole, ["toggle"]) if !is_release(args) => (effect, EffectTo::On(None), 0.0),
        (EffectPart::Value(value), how) => {
            let (to, relative, fade) = value_or_step(value == EffectValue::Range, how, args)?;
            (effect, EffectTo::Value { value, to: to * part.scale(), relative }, fade)
        }
        _ => return None,
    })
}

/// What the end of an address says a property is to be, and its arguments: a value or (`true`) a step, and the seconds
/// that takes. `level`: in dB, where `-inf` is silence.
fn value_or_step(level: bool, how: &[&str], args: &[OscType]) -> Option<(f64, bool, f64)> {
    let (value, relative, fade) = match how {
        [] if level => (decibels(args.first())?, false, number(args.get(1))),
        [] => (number(args.first())?, false, number(args.get(1))),
        ["+" | "relative"] => (number(args.first())?, true, number(args.get(1))),
        ["-"] => (-number(args.first())?, true, number(args.get(1))),
        // The step in the address leaves the argument to a button.
        [sign @ ("+" | "-"), step] if !is_release(args) => {
            let step = step.parse::<f64>().ok().filter(|step| step.is_finite())?;
            (if *sign == "-" { -step } else { step }, true, None)
        }
        _ => return None,
    };
    Some((value, relative, fade.unwrap_or(0.0).max(0.0)))
}

/// What an address `/bus/{name}/…` does to the live fader of the bus called `name`; `verb` is the rest of it in lower
/// case: `volume dB [secs]`, `mute 0|1`, `mute/toggle`, its effects (see `on_effect`) and `reset` (back to
/// the saved level and effects, unmuted). The volume takes steps as
/// a cue's does ([`on_cue`]). Never changes the show.
fn on_bus(show: &Show, name: &str, verb: &[&str], args: &[OscType]) -> Option<Control> {
    let bus = bus_named(show, name)?.id.clone();
    Some(match verb {
        ["volume", how @ ..] => {
            let (db, relative, fade) = value_or_step(true, how, args)?;
            Control::BusLevel { bus, db, fade, relative }
        }
        ["mute"] => Control::BusMute { bus, muted: Some(flag(args.first())?) },
        ["mute", "toggle"] if !is_release(args) => Control::BusMute { bus, muted: None },
        ["reset"] if !is_release(args) => Control::BusReset { bus: Some(bus) },
        verb => {
            let (effect, to, fade) = on_effect(verb, args)?;
            Control::BusEffect { bus, effect, to, fade }
        }
    })
}

/// QLab's levels, as far as they are the cue's volume: `level {in} {out} dB`, `level/{in}/{out} dB`,
/// `sliderLevel {out} dB` and `sliderLevel/{out} dB`, where 0 is the main level (no others here), and `level dB` in
/// short. Returns what follows in the address and the arguments from the level on. Without a level the long forms ask
/// for it in QLab, so they set nothing.
fn main_level<'v, 'a, 'b>(
    verb: &'v [&'a str],
    args: &'b [OscType],
) -> Option<(&'v [&'a str], &'b [OscType])> {
    let is_main = |arg: &OscType| number(Some(arg)) == Some(0.0);
    match (verb, args) {
        (["level", "0", "0", how @ ..] | ["sliderlevel", "0", how @ ..], _) => Some((how, args)),
        (["level", how @ ..], [input, output, level @ ..]) if !level.is_empty() => {
            (is_main(input) && is_main(output)).then_some((how, level))
        }
        (["level", how @ ..], [] | [_]) => Some((how, args)),
        (["sliderlevel", how @ ..], [output, level @ ..]) if !level.is_empty() => {
            is_main(output).then_some((how, level))
        }
        _ => None,
    }
}

/// What an address that is not a cue's does, see [`incoming`]; `words` are its `parts` in lower case, which are only
/// needed for names.
pub(crate) fn on_show(
    show: &Show,
    named: &Named,
    words: &[&str],
    parts: &[&str],
    args: &[OscType],
) -> Option<Incoming> {
    let listed = |name: &str| cues_named(show, named, name, true).first().copied();
    let control = |c: Control| Some(Incoming::Control(c));
    // Addresses that carry a value, where 0 is one.
    match words {
        [verb @ ("loadat" | "startat")] => return control(load_or_start(verb, None, args)?),
        ["bus", _, verb @ ..] => return control(on_bus(show, parts[1], verb, args)?),
        _ => {}
    }
    let released = is_release(args);
    if let ["board", "press", page, cell] = words {
        // The same button while it is held, whatever is there by now.
        let held = format!("{page}/{cell}");
        if released {
            return Some(Incoming::LetGo(held));
        }
        let page = page_named(show, page)?;
        let index = cell.parse::<usize>().ok().filter(|index| *index >= 1)? - 1;
        let columns = usize::from(page.columns.max(1));
        let cell = Cell::new(u8::try_from(index % columns).ok()?, u8::try_from(index / columns).ok()?);
        return Some(match press_of(page.at(cell)?) {
            Action::StartCue(cue) => Incoming::Press(held, cue),
            action => Incoming::Action(action),
        });
    }
    if released {
        return None;
    }
    let action = match words {
        // A fade over a time given in the address.
        ["fade", time] => return control(Control::FadeAll { time: seconds(time)? }),
        ["board", "fade"] => Action::FadeBoard,
        ["board", "stop"] => Action::StopBoard,
        ["board", "page", "next"] => Action::PageNext,
        ["board", "page", "previous" | "prev"] => Action::PagePrev,
        ["board", "page", page] => Action::OpenPage(page_named(show, page)?.id),
        ["preview", "stop"] => Action::StopPreview,
        ["go"] => Action::Go,
        ["go", _] => Action::GoCue(listed(parts[1])?),
        // `hardStop` is QLab's name.
        ["stop" | "hardstop"] => Action::StopAll,
        ["panic"] => Action::Panic,
        ["oops"] => Action::Oops,
        ["reset"] => Action::ResetShow,
        ["reset", "edits"] => return Some(Incoming::ResetEdits),
        ["takeover"] => return Some(Incoming::TakeOver),
        ["fade"] => Action::FadeAll,
        ["pause"] => Action::PauseAll,
        ["resume"] => Action::ResumeAll,
        ["pausetoggle" | "togglepause"] | ["pause", "toggle"] => Action::TogglePauseAll,
        // `playbackPosition` is QLab's other name of the playhead.
        ["playhead" | "select" | "playbackposition", to] => match *to {
            "next" => Action::PlayheadNext,
            "previous" | "prev" => Action::PlayheadPrev,
            // `nextSequence` and `previousSequence` are QLab's names.
            "nextscene" | "nextsequence" => Action::SceneNext,
            "previousscene" | "prevscene" | "previoussequence" => Action::ScenePrev,
            "running" => Action::PlayheadToRunning,
            _ => Action::SetPlayhead(cues_named(show, named, parts[1], false).first().copied()?),
        },
        ["playheadid" | "select_id" | "playbackpositionid", id] => {
            Action::SetPlayhead(cue_by_id(show, id, false).first().copied()?)
        }
        ["stopwatch", _, verb] => {
            let action = match *verb {
                "start" => StopwatchAction::Start,
                "stop" => StopwatchAction::Stop,
                "reset" => StopwatchAction::Reset,
                "restart" => StopwatchAction::Restart,
                _ => return None,
            };
            let watch = stopwatch_named(show, parts[1])?.id.clone();
            return control(Control::Stopwatch { watch, action });
        }
        _ => return None,
    };
    Some(Incoming::Action(action))
}

/// A soundboard page by its number, counted from 1, or else by its name in any case.
pub(crate) fn page_named<'a>(show: &'a Show, name: &str) -> Option<&'a BoardPage> {
    let numbered = name.parse::<usize>().ok().and_then(|number| show.soundboard.get(number.checked_sub(1)?));
    numbered.or_else(|| show.soundboard.iter().find(|page| same_name(&page.name, name)))
}

/// An IPv4 address, or a range of them (`192.168.1.0/24`), OSC may come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderRange {
    network: u32,
    mask: u32,
}

impl SenderRange {
    fn contains(self, address: Ipv4Addr) -> bool {
        u32::from(address) & self.mask == self.network
    }
}

/// Neither an IPv4 address nor a range of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoSenderRange;

impl FromStr for SenderRange {
    type Err = NoSenderRange;

    fn from_str(text: &str) -> Result<Self, NoSenderRange> {
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, bits.parse().map_err(|_| NoSenderRange)?),
            None => (text, 32_u32),
        };
        let address: Ipv4Addr = address.parse().map_err(|_| NoSenderRange)?;
        let host_bits = 32_u32.checked_sub(bits).ok_or(NoSenderRange)?;
        let mask = u32::MAX.checked_shl(host_bits).unwrap_or(0);
        Ok(Self { network: u32::from(address) & mask, mask })
    }
}

/// Whether OSC from `sender` is taken: `allowed` has its address (`None` = any), or it is this computer's own
/// (127.0.0.1). UDP has no proof of the sender: this keeps out devices that are not meant, not a forged address.
fn takes_from(allowed: Option<&[SenderRange]>, sender: IpAddr) -> bool {
    let Some(allowed) = allowed else { return true };
    match sender {
        IpAddr::V4(address) => address.is_loopback() || allowed.iter().any(|range| range.contains(address)),
        // The socket is an IPv4 one.
        IpAddr::V6(_) => false,
    }
}

/// What an [`OscListener`] received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received<'a> {
    Packet(&'a [u8]),
    /// An OSC cue of this program sent it here: nothing of it is taken.
    Own,
}

/// Receives OSC on a UDP port in its own thread; dropping it stops the thread.
pub struct OscListener {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl OscListener {
    /// `allowed`: whom packets are taken from, besides this computer; `None` = anyone. Others are dropped unread.
    pub fn start(
        port: u16,
        allowed: Option<Vec<SenderRange>>,
        on_packet: impl FnMut(Received<'_>) + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_polling(port, allowed, LISTEN_POLL, on_packet)
    }

    /// `poll`: how often the thread looks whether it should stop, should the wake-up of `drop` not arrive.
    fn start_polling(
        port: u16,
        allowed: Option<Vec<SenderRange>>,
        poll: Duration,
        mut on_packet: impl FnMut(Received<'_>) + Send + 'static,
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
                    Ok((len, sender)) => {
                        if is_own(sender) {
                            on_packet(Received::Own);
                        } else if takes_from(allowed.as_deref(), sender.ip()) {
                            on_packet(Received::Packet(&buf[..len]));
                        }
                    }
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

    use jq_show::{BoardPage, Cue, CueKind, EffectType, EffectValue, NetDevice, Stopwatch, WaitCue};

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

    /// What a message asks for that addresses one cue at most, with nothing running or selected.
    fn incoming(show: &Show, address: &str, args: &[OscType]) -> Option<Incoming> {
        let named = Named { playhead: None, active: &Vec::new, selected: None };
        let mut all = super::incoming(show, &named, address, args);
        assert!(all.len() <= 1, "{all:?}");
        all.pop()
    }

    #[test]
    fn an_address_found_once_outlasts_a_failed_lookup() {
        let (lookups, now) = (Lookups::default(), Instant::now());
        let gone = || Err(Detail::text("not found"));
        let note = |found| note_lookup(&lookups, "desk:1".into(), found, now);
        let at = |port| SocketAddr::from(([10, 0, 0, 5], port));
        assert_eq!(note(gone()), gone());
        assert_eq!(note(Ok(at(1))), Ok(at(1)));
        assert_eq!(note(gone()), Ok(at(1)));
        assert_eq!(lookup(&lookups, "desk:1", now), Some(Ok(at(1))));
        assert_eq!(note(Ok(at(2))), Ok(at(2)));
    }

    #[test]
    fn names_are_found_in_any_case_and_with_spaces_around_them() {
        use crate::busses::bus_named;
        use crate::runner::stopwatch_named;

        let mut show = Show::default();
        show.busses[0].name = "Foyer ".into();
        let watch = |id: &str, name: &str| Stopwatch { id: id.into(), name: name.into(), countdown: None };
        // The second has the first one's name as its id: a name goes before an id.
        show.stopwatches = vec![watch("a", "Act 1 "), watch("b", "a")];
        let page = |name: &str| BoardPage::new(name.into());
        show.soundboard = vec![page("Music"), page(" Rain")];

        for name in ["foyer", " FOYER"] {
            assert_eq!(bus_named(&show, name).map(|bus| &bus.id), Some(&show.busses[0].id), "{name}");
        }
        for (name, id) in [("act 1", "a"), (" Act 1", "a"), ("A", "b"), ("b", "b")] {
            assert_eq!(stopwatch_named(&show, name).map(|watch| watch.id.as_str()), Some(id), "{name}");
        }
        for (name, at) in [("rain", 1), ("RAIN ", 1), ("2", 1), ("music", 0)] {
            assert_eq!(page_named(&show, name).map(|page| page.id), Some(show.soundboard[at].id), "{name}");
        }
        assert!(bus_named(&show, "hall").is_none() && stopwatch_named(&show, "c").is_none());
    }

    #[test]
    fn a_listener_stops_at_once() {
        // Far longer than a busy machine needs, far shorter than waiting for the next look.
        let (poll, at_once) = (Duration::from_secs(300), Duration::from_secs(60));
        let listener = OscListener::start_polling(0, None, poll, |_| panic!("nothing was sent")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let began = Instant::now();
        drop(listener);
        assert!(began.elapsed() < at_once, "took {:?}", began.elapsed());
    }

    #[test]
    fn a_sender_is_an_address_or_a_range() {
        let takes = |allowed: &str, sender: &str| {
            let allowed: Vec<SenderRange> = allowed.split(' ').map(|text| text.parse().unwrap()).collect();
            takes_from(Some(&allowed), sender.parse().unwrap())
        };
        assert!(takes("10.0.0.5", "10.0.0.5"));
        assert!(!takes("10.0.0.5", "10.0.0.6"));
        assert!(takes("10.0.0.5 10.0.0.6", "10.0.0.6"));
        // The bits of the host do not count.
        assert!(takes("192.168.1.7/24", "192.168.1.200"));
        assert!(!takes("192.168.1.7/24", "192.168.2.7"));
        assert!(takes("0.0.0.0/0", "8.8.8.8"));
        for text in ["", "desk", "10.0.0", "10.0.0.256", "10.0.0.5:8000", "10.0.0.0/33", "10.0.0.0/", "::1"] {
            assert_eq!(text.parse::<SenderRange>(), Err(NoSenderRange), "{text}");
        }
    }

    #[test]
    fn without_a_list_anyone_may_send_and_with_one_this_computer_still_may() {
        let [desk, own] = ["10.0.0.5", "127.0.0.1"].map(|text| text.parse().unwrap());
        assert!(takes_from(None, desk));
        assert!(!takes_from(Some(&[]), desk));
        assert!(takes_from(Some(&[]), own));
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
        assert_eq!(action("/playhead/running", &[]), Some(Action::PlayheadToRunning));
        assert_eq!(action("/cue/12.5/keep", &[]), Some(Action::KeepCue(id)));
        assert_eq!(action("/hardStop", &[]), Some(Action::StopAll), "QLab's name");
        assert_eq!(action("/oops", &[]), Some(Action::Oops));
        assert_eq!(action("/reset", &[]), Some(Action::ResetShow));
        assert_eq!(action("/reset", &[OscType::Int(0)]), None, "button release");
        assert_eq!(incoming(&show, "/reset/edits", &[]), Some(Incoming::ResetEdits));
        let cue = show.cues[0].id;
        let armed = |address: &str, args: &[OscType]| {
            incoming(&show, &address.replace('#', &show.cues[0].number), args)
        };
        assert_eq!(armed("/cue/#/armed", &[OscType::Int(0)]), Some(Incoming::Arm(cue, Some(false))));
        assert_eq!(armed("/cue/#/armed", &[OscType::Bool(true)]), Some(Incoming::Arm(cue, Some(true))));
        assert_eq!(armed("/cue/#/armed", &[]), None, "in QLab a question");
        assert_eq!(armed("/cue/#/armed/toggle", &[]), Some(Incoming::Arm(cue, None)));
        assert_eq!(armed("/cue/#/armed/toggle", &[OscType::Int(0)]), None, "a button's release");
        assert_eq!(action("/cue/12.5/hardStop", &[]), Some(Action::StopCue(id)));
        assert_eq!(action("/cue/12.5/cancelfollow", &[]), Some(Action::CancelFollow(id)));
        for (address, does) in [
            ("/cue/12.5/nextitem", Action::NextItem(id)),
            ("/cue/12.5/jumpend", Action::JumpEnd(id)),
            ("/preview/stop", Action::StopPreview),
        ] {
            assert_eq!(action(address, &[]), Some(does), "{address}");
            assert_eq!(action(address, &[OscType::Int(1)]), Some(does), "{address}: a press");
            assert_eq!(action(address, &[OscType::Int(0)]), None, "{address}: a release");
        }
        assert_eq!(action("/preview", &[]), None);
    }

    #[test]
    fn flags_are_put_up_and_taken_off() {
        let show = show_with(&["1", "2", "21"]);
        let cue = show.cues[0].id;
        let flag = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Flag(of, to)) => {
                assert_eq!(of, cue, "{address}");
                Some(to)
            }
            None => None,
            other => panic!("{other:?}"),
        };
        let text = |note: &str| OscType::String(note.into());
        for address in ["/cue/1/flag", "/cue/1/flagged"] {
            assert_eq!(flag(address, &[OscType::Int(1)]), Some(FlagTo::On));
            assert_eq!(flag(address, &[OscType::Bool(true)]), Some(FlagTo::On));
            assert_eq!(flag(address, &[OscType::Float(0.0)]), Some(FlagTo::Off), "a value here, no release");
            assert_eq!(flag(address, &[text("Too loud?")]), Some(FlagTo::Note("Too loud?".into())));
            assert_eq!(flag(address, &[text("")]), Some(FlagTo::Note(String::new())));
            assert_eq!(flag(address, &[]), None, "in QLab a question");
        }
        assert_eq!(flag("/cue/1/flag/toggle", &[]), Some(FlagTo::Toggle));
        assert_eq!(flag("/cue/1/flag/toggle", &[OscType::Int(1)]), Some(FlagTo::Toggle));
        assert_eq!(flag("/cue/1/flag/toggle", &[OscType::Int(0)]), None, "a button's release");
        assert_eq!(flag("/cue/9/flag", &[OscType::Int(1)]), None, "unknown cue");
    }

    #[test]
    fn next_item_jump_end_and_flag_take_every_way_to_name_cues() {
        let show = show_with(&["1", "2", "21"]);
        let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
        let running = [ids[0], ids[2]];
        let selected = [ids[1], ids[2]];
        let named = Named { playhead: Some(ids[1]), active: &|| running.to_vec(), selected: Some(&selected) };
        let by_id = format!("/cue_id/{}", ids[0].0);
        for (name, cues) in [
            ("/cue/2*", &ids[1..]),
            ("/cue/selected", &selected[..]),
            ("/cue/playhead", &ids[1..2]),
            ("/cue/running", &running[..]),
            (by_id.as_str(), &ids[..1]),
        ] {
            let does = |verb: &str| super::incoming(&show, &named, &format!("{name}/{verb}"), &[]);
            let each = |one: &dyn Fn(CueId) -> Incoming| cues.iter().map(|cue| one(*cue)).collect::<Vec<_>>();
            assert_eq!(does("nextitem"), each(&|cue| Incoming::Action(Action::NextItem(cue))), "{name}");
            assert_eq!(does("jumpend"), each(&|cue| Incoming::Action(Action::JumpEnd(cue))), "{name}");
            assert_eq!(does("flag/toggle"), each(&|cue| Incoming::Flag(cue, FlagTo::Toggle)), "{name}");
        }
        assert_eq!(incoming(&show, "/cue/selected/flag/toggle", &[]), Some(Incoming::OnSelected));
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
        assert_eq!(action("/cue/12.5/go", &[]), Some(Action::GoCue(id)));
        assert_eq!(action("/cue/12.5/go", &[OscType::Int(0)]), None, "button release");
        assert_eq!(action("/go", &[OscType::String("12.5".into())]), Some(Action::GoCue(id)), "QLab's form");
        assert_eq!(action("/go", &[OscType::String("99".into())]), None, "unknown cue");
        assert_eq!(action("/go", &[OscType::String("12*".into())]), Some(Action::GoCue(id)), "a pattern");
        let selected = incoming(&show, "/go", &[OscType::String("selected".into())]);
        assert_eq!(selected, Some(Incoming::OnSelected), "as /go/selected");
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
        for list_only in ["start", "go", "restart"] {
            assert_eq!(action(&format!("/cue/1.1/{list_only}")), None, "{list_only}: main list only");
        }
        // The runner takes the group for it.
        for address in ["/select/1.1", "/playhead/1.1", "/cue/1.1/playhead"] {
            assert_eq!(action(address), Some(Action::SetPlayhead(id)), "{address}");
        }
        assert_eq!(action("/go/1.1"), None);
        assert_eq!(
            incoming(&show, "/cue/1.1/volume", &[OscType::Float(-3.0)]),
            Some(Incoming::Control(Control::Volume { cue: id, db: -3.0, fade: 0.0, relative: false }))
        );
    }

    #[test]
    fn a_number_means_a_cue_of_the_main_list_first_and_never_a_scene() {
        let mut show = show_with(&["2", "a3", "4"]);
        show.cues[0].kind = CueKind::Scene(jq_show::SceneCue {});
        let mut inner = show_with(&["5", "4", "2"]).cues;
        let ids: Vec<CueId> = inner.iter().map(|cue| cue.id).collect();
        inner[0].number = " 5 ".into();
        let group = jq_show::GroupCue { cues: inner, ..Default::default() };
        show.cues.insert(0, Cue::new(CueKind::Group(group)));
        let find = |number: &str| cue_numbered(&show, number).map(|cue| cue.id);
        assert_eq!(find("2"), Some(ids[2]), "not the marker");
        assert_eq!(find(" A3 "), Some(show.cues[2].id));
        assert_eq!(find("4"), Some(show.cues[3].id), "the main list's, though the group comes first");
        assert_eq!(find("5"), Some(ids[0]));
        assert_eq!((find("9"), find(" ")), (None, None));
        assert_eq!(incoming(&show, "/go/2", &[]), None);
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
            Some(Control::Stopwatch { watch: "w1".into(), action: StopwatchAction::Start })
        );
        assert_eq!(control("/stopwatch/w1/restart", &[f(0.0)]), None, "button release");
        assert_eq!(control("/stopwatch/pause/start", &[]), None, "unknown stopwatch");
        assert_eq!(control("/cue/99/volume", &[f(-6.0)]), None, "unknown cue");
    }

    /// The cues an address stops.
    fn stopped(show: &Show, named: &Named, address: &str) -> Vec<CueId> {
        super::incoming(show, named, address, &[])
            .into_iter()
            .map(|incoming| match incoming {
                Incoming::Action(Action::StopCue(id)) => id,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// A group holding one wait cue numbered `inside`.
    fn group_with(number: &str, inside: &str) -> Cue {
        let mut inner = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        inner.number = inside.into();
        let mut group =
            Cue::new(CueKind::Group(jq_show::GroupCue { cues: vec![inner], ..Default::default() }));
        group.number = number.into();
        group
    }

    #[test]
    fn names_stand_for_the_cues_of_the_moment() {
        let mut show = show_with(&["1", "2", "3"]);
        let group = group_with("4", "4.1");
        let inside = group.descendants()[0];
        show.cues.push(group);
        let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
        let running = || vec![ids[1], ids[2]];
        let selected = [inside, ids[2], ids[0]];
        let named = Named { playhead: Some(ids[0]), active: &running, selected: Some(&selected) };
        assert_eq!(stopped(&show, &named, "/cue/playhead/stop"), [ids[0]]);
        assert_eq!(stopped(&show, &named, "/cue/playbackPosition/stop"), [ids[0]], "QLab's other name");
        assert_eq!(stopped(&show, &named, "/cue/running/stop"), running());
        assert_eq!(stopped(&show, &named, "/cue/selected/stop"), selected);
        let all = |address: &str| super::incoming(&show, &named, address, &[]);
        let action = |action| [Incoming::Action(action)];
        assert_eq!(
            all("/cue/selected/start"),
            selected.map(|cue| Incoming::Action(Action::StartCue(cue))),
            "also inside a group"
        );
        assert_eq!(
            all("/cue/selected/restart"),
            selected.map(|cue| Incoming::Action(Action::RestartCue(cue))),
            "as the key"
        );
        assert_eq!(all("/cue/4.1/start"), [], "by its number only in the main list");
        // The runner puts it on the group.
        assert_eq!(all("/cue/selected/playhead"), action(Action::SetPlayhead(inside)), "one playhead");
        assert_eq!(all("/playhead/selected"), action(Action::SetPlayhead(inside)));
        assert_eq!(all("/go/selected"), action(Action::GoCue(ids[2])));
        assert_eq!(all("/cue/selected/go"), action(Action::GoCue(ids[2])), "one GO");
        assert_eq!(all("/cue/running/preview"), action(Action::Preview(ids[1])), "one preview");
        // Without the selection the message is left to who knows it.
        let unknown = Named { playhead: None, active: &running, selected: None };
        for address in ["/cue/selected/stop", "/workspace/x/cue/selected/volume", "/playhead/selected"] {
            let incoming = super::incoming(&show, &unknown, address, &[]);
            assert_eq!(incoming, [Incoming::OnSelected], "{address}");
        }
        let nothing = Named { playhead: None, active: &Vec::new, selected: Some(&[]) };
        for name in ["playhead", "running", "selected"] {
            assert_eq!(stopped(&show, &nothing, &format!("/cue/{name}/stop")), []);
        }
    }

    #[test]
    fn patterns_address_every_cue_they_fit() {
        let mut show = show_with(&["1", "1.5", "12", "A1", ""]);
        show.cues.push(group_with("20", "12.1"));
        let mut scene = Cue::new(CueKind::Scene(Default::default()));
        scene.number = "13".into();
        show.cues.push(scene);
        let named = Named { playhead: None, active: &Vec::new, selected: None };
        let numbers = |address: &str| -> Vec<String> {
            let ids = stopped(&show, &named, address);
            ids.into_iter().map(|id| show.cue(id).unwrap().number.clone()).collect()
        };
        assert_eq!(numbers("/cue/*/stop"), ["1", "1.5", "12", "A1", "", "20"], "a group for all inside it");
        assert_eq!(numbers("/cue/1*/stop"), ["1", "1.5", "12", "12.1"], "its group does not fit");
        assert_eq!(numbers("/cue/1?/stop"), ["12"], "no scene marker");
        assert_eq!(numbers("/cue/?*/stop"), ["1", "1.5", "12", "A1", "20"], "only numbered ones");
        assert_eq!(numbers("/cue/[A-C]1/stop"), ["A1"]);
        assert_eq!(numbers("/cue/[!A-C]*[25]/stop"), ["1.5", "12"]);
        assert_eq!(numbers("/cue/1.5/stop"), ["1.5"], "a number is no pattern");
        assert_eq!(numbers("/cue/a1/stop"), ["A1"], "in either case");
        assert_eq!(numbers("/cue/a*/stop"), ["A1"]);
        assert!(numbers("/cue//stop").is_empty(), "nothing is no number");
        assert!(numbers("/cue/[1/stop").is_empty(), "an open bracket is one");
        let starts = super::incoming(&show, &named, "/cue/12*/start", &[]);
        assert_eq!(starts, [Incoming::Action(Action::StartCue(show.cues[2].id))], "the main list only");
        // A number with such signs in it is itself.
        show.cues[0].number = "1*".into();
        assert_eq!(stopped(&show, &named, "/cue/1*/stop"), [show.cues[0].id]);
        // Many stars do not take long.
        let pattern = Like::parse(&"*a".repeat(2000));
        assert!(!is_like(&pattern, &"a".repeat(1999)));
        assert!(is_like(&pattern, &"a".repeat(2000)));
    }

    #[test]
    fn a_pattern_survives_the_packet() {
        let message = OscMessage { address: "/cue/[1-3]*?/stop".into(), args: vec![] };
        assert_eq!(decode(&encode(&message).unwrap())[0].0, "/cue/[1-3]*?/stop");
    }

    #[test]
    fn an_id_addresses_a_cue_whatever_its_number() {
        let mut show = show_with(&["1", "2"]);
        let group = group_with("3", "");
        let inside = group.descendants()[0];
        show.cues.push(group);
        let id = show.cues[1].id;
        let start = Some(Incoming::Action(Action::StartCue(id)));
        assert_eq!(incoming(&show, &format!("/cue_id/{}/start", id.0), &[]), start);
        let upper = id.0.to_string().to_uppercase();
        assert_eq!(incoming(&show, &format!("/workspace/show/cue_id/{upper}/start"), &[]), start);
        let playhead = incoming(&show, &format!("/playheadID/{}", id.0), &[]);
        assert_eq!(playhead, Some(Incoming::Action(Action::SetPlayhead(id))));
        let stop = incoming(&show, &format!("/cue_id/{}/stop", inside.0), &[]);
        assert_eq!(stop, Some(Incoming::Action(Action::StopCue(inside))));
        assert_eq!(incoming(&show, &format!("/cue_id/{}/start", inside.0), &[]), None, "main list only");
        assert_eq!(incoming(&show, "/cue_id/2/start", &[]), None, "a number is no id");
    }

    #[test]
    fn values_take_steps() {
        let show = show_with(&["1"]);
        let cue = show.cues[0].id;
        let control = |address: &str, args: &[OscType]| match incoming(&show, address, args) {
            Some(Incoming::Control(c)) => Some(c),
            None => None,
            other => panic!("{other:?}"),
        };
        let (f, i) = (OscType::Float, OscType::Int);
        let volume = |db, fade| Some(Control::Volume { cue, db, fade, relative: true });
        assert_eq!(control("/cue/1/volume/+", &[f(3.0)]), volume(3.0, 0.0));
        assert_eq!(control("/cue/1/volume/-", &[f(3.0), f(2.0)]), volume(-3.0, 2.0));
        assert_eq!(control("/cue/1/volume/+/1.5", &[]), volume(1.5, 0.0));
        assert_eq!(control("/cue/1/volume/-/1.5", &[i(1)]), volume(-1.5, 0.0), "a press");
        assert_eq!(control("/cue/1/volume/-/1.5", &[i(0)]), None, "a release");
        assert_eq!(control("/cue/1/volume/+", &[]), None, "no step");
        assert_eq!(control("/cue/1/volume/+/loud", &[]), None);
        assert_eq!(
            control("/cue/1/pan/+", &[f(0.5)]),
            Some(Control::Pan { cue, pan: 0.5, fade: 0.0, relative: true })
        );
        let rate = |rate, transpose| Some(Control::Rate { cue, rate, transpose, relative: true, fade: 0.0 });
        assert_eq!(control("/cue/1/rate/-/5", &[]), rate(Some(-5.0), None));
        assert_eq!(control("/cue/1/transpose/+", &[i(2)]), rate(None, Some(2.0)));
        assert_eq!(control("/cue/1/pitch/relative", &[i(2)]), rate(None, Some(2.0)));
        assert_eq!(
            control("/cue/1/position/-/10", &[]),
            Some(Control::Position { cue, to: PositionTo::Relative { secs: -10.0 } })
        );
        assert_eq!(control("/cue/1/mark/+", &[i(1)]), None, "only what has steps");
    }

    /// QLab's `playbackPositionId` and `nextScene` are typed in many ways, and every address takes all of them.
    #[test]
    fn upper_and_lower_case_do_not_count_in_an_address() {
        let mut show = show_with(&["1", "2b"]);
        show.stopwatches.push(Stopwatch { id: "w".into(), name: "Act".into(), countdown: None });
        show.soundboard = vec![BoardPage::new("Stings".into())];
        let id = show.cues[0].id;
        let playhead = [id];
        let on = [OscType::Int(1)];
        let read = |address: &str| {
            let named =
                Named { playhead: Some(id), active: &|| playhead.to_vec(), selected: Some(&playhead) };
            super::incoming(&show, &named, address, &on)
        };
        let by_id = format!("/playheadID/{}", id.0);
        let addresses = [
            "/go",
            "/go/2b",
            "/hardStop",
            "/panic",
            "/fade/2.5",
            "/reset/edits",
            "/takeOver",
            "/togglePause",
            "/loadAt",
            "/startAt",
            "/playhead/nextScene",
            "/select/previousSequence",
            "/playbackPosition/2b",
            "/playhead/selected",
            &by_id,
            "/workspace/hamlet/cue/2b/startAt",
            "/cue/running/stop",
            "/cue/playbackPosition/exitLoop",
            "/cue/2b/nextItem",
            "/cue/2b/jumpEnd",
            "/cue/2b/Flag",
            "/cue/2b/flag/Toggle",
            "/preview/Stop",
            "/bus/main/mute",
            "/board/page/next",
            "/board/page/stings",
            "/stopwatch/act/restart",
        ];
        for address in addresses {
            let does = read(address);
            assert_eq!(does.len(), 1, "{address}");
            assert_eq!(read(&address.to_lowercase()), does, "{address}");
            assert_eq!(read(&address.to_uppercase()), does, "{address}");
        }
    }

    #[test]
    fn qlabs_names_work() {
        let show = show_with(&["1"]);
        let cue = show.cues[0].id;
        let all = |address: &str, args: &[OscType]| incoming(&show, address, args);
        let (f, i) = (OscType::Float, OscType::Int);
        let action = |action| Some(Incoming::Action(action));
        assert_eq!(all("/workspace/hamlet/go", &[]), action(Action::Go));
        assert_eq!(all("/workspace/hamlet/cue/1/stop", &[]), action(Action::StopCue(cue)));
        assert_eq!(all("/workspace/hamlet", &[]), None);
        assert_eq!(all("/playbackPosition/next", &[]), action(Action::PlayheadNext));
        assert_eq!(all("/playbackPosition/1", &[]), action(Action::SetPlayhead(cue)));
        assert_eq!(all("/cue/1/togglePause", &[]), action(Action::TogglePauseCue(cue)));
        assert_eq!(all("/cue/1/pause/toggle", &[]), action(Action::TogglePauseCue(cue)));
        assert_eq!(all("/togglePause", &[]), action(Action::TogglePauseAll));
        assert_eq!(all("/pause/toggle", &[]), action(Action::TogglePauseAll));
        assert_eq!(all("/cue/1/preview", &[i(1)]), action(Action::Preview(cue)));
        assert_eq!(all("/cue/1/preview", &[i(0)]), None, "button release");
        let to = |db, relative| Some(Incoming::Control(Control::Volume { cue, db, fade: 0.0, relative }));
        assert_eq!(all("/cue/1/level", &[i(0), i(0), f(-6.0)]), to(-6.0, false));
        assert_eq!(all("/cue/1/level/0/0", &[f(-6.0)]), to(-6.0, false));
        assert_eq!(all("/cue/1/level/0/0/live", &[f(-6.0)]), to(-6.0, false));
        assert_eq!(all("/cue/1/level/0/0/+/live", &[f(2.0)]), to(2.0, true));
        assert_eq!(all("/cue/1/level", &[f(-6.0)]), to(-6.0, false));
        assert_eq!(all("/cue/1/sliderLevel/0", &[f(-6.0)]), to(-6.0, false));
        assert_eq!(all("/cue/1/sliderLevel", &[i(0), f(-6.0)]), to(-6.0, false));
        let silent = [OscType::String("-inf".into())];
        assert_eq!(all("/cue/1/level/0/0", &silent), to(f64::NEG_INFINITY, false));
        assert_eq!(all("/cue/1/volume", &silent), to(f64::NEG_INFINITY, false));
        // Questions in QLab, and levels there are none of here.
        assert_eq!(all("/cue/1/level", &[i(0), i(0)]), None);
        assert_eq!(all("/cue/1/level/0/0", &[]), None);
        assert_eq!(all("/cue/1/sliderLevel", &[i(0)]), None);
        assert_eq!(all("/cue/1/level", &[i(1), i(0), f(-6.0)]), None);
        assert_eq!(all("/cue/1/level/1/0", &[f(-6.0)]), None);
        assert_eq!(all("/cue/1/sliderLevel/2", &[f(-6.0)]), None);
        let pitch = Control::Rate { cue, rate: None, transpose: Some(2.0), relative: false, fade: 1.0 };
        assert_eq!(all("/cue/1/pitch", &[i(2), f(1.0)]), Some(Incoming::Control(pitch)));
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
    fn plain_text_is_read_line_by_line() {
        let one = |line: &str| {
            let mut messages = decode_text(line.as_bytes());
            assert_eq!(messages.len(), 1, "{line:?}");
            messages.remove(0)
        };
        let string = |text: &str| OscType::String(text.into());
        assert_eq!(one("/go"), ("/go".into(), vec![]));
        assert_eq!(one("  /go\r\n"), ("/go".into(), vec![]));
        assert_eq!(one("/go\0"), ("/go".into(), vec![]));
        assert_eq!(
            one("/cue/1/volume -6  2.5"),
            ("/cue/1/volume".into(), vec![OscType::Int(-6), OscType::Float(2.5)])
        );
        assert_eq!(one("/go \"12\""), ("/go".into(), vec![string("12")]), "quoted, a number is a string");
        assert_eq!(one("/cue/1/volume -inf"), ("/cue/1/volume".into(), vec![string("-inf")]));
        assert_eq!(
            one(r#"/a "b \"c\" \\" d 1"#),
            ("/a".into(), vec![string(r#"b "c" \"#), string("d"), OscType::Int(1)])
        );
        assert_eq!(one("/a \"open end"), ("/a".into(), vec![string("open end")]));
        let several = decode_text("/go\n\nhello\n/cue/Ö/stop".as_bytes());
        assert_eq!(several, [("/go".into(), vec![]), ("/cue/Ö/stop".into(), vec![])]);
        assert!(decode_text(b"").is_empty());
        assert!(decode_text(&[b'/', 0xff]).is_empty(), "no text");
    }

    #[test]
    fn typed_arguments_are_read_by_their_look() {
        let text = |text: &str| OscArg::String(text.into());
        assert_eq!(
            typed_args(r#" 1 -2 1.0 0,5 .5 1e3 1.5e-2 go "two words" "3" "a \"b\" \\" inf 1.2.3 "open end"#),
            [
                OscArg::Int(1),
                OscArg::Int(-2),
                OscArg::Float(1.0),
                OscArg::Float(0.5),
                OscArg::Float(0.5),
                OscArg::Float(1000.0),
                OscArg::Float(0.015),
                text("go"),
                text("two words"),
                text("3"),
                text("a \"b\" \\"),
                text("inf"),
                text("1.2.3"),
                text("open end"),
            ]
        );
        let huge = "9".repeat(50);
        assert_eq!(
            typed_args(&format!("{huge} -{huge}.0")),
            [OscArg::Float(f32::MAX), OscArg::Float(f32::MIN)]
        );
        assert_eq!(typed_args(""), []);
    }

    #[test]
    fn typed_arguments_read_back_as_they_were() {
        let strings = ["go", "two words", "12", "1e3", "0,5", "", "a \"b\"", r"C:\x", r"C:\x y\"];
        let args: Vec<OscArg> =
            [OscArg::Int(7), OscArg::Float(1.0), OscArg::Float(0.25), OscArg::Float(f32::MAX)]
                .into_iter()
                .chain(strings.map(|text| OscArg::String(text.into())))
                .collect();
        assert!(args_text(&args).starts_with("7 1.0 0.25 "));
        assert_eq!(typed_args(&args_text(&args)), args);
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
            Some(Incoming::Press(_, cue)) => Some(Action::StartCue(cue)),
            None => None,
            other => panic!("{other:?}"),
        };
        let let_go = |address: &str| incoming(&show, address, &[OscType::Int(0)]);
        let (on, off) = ([OscType::Int(1)], [OscType::Int(0)]);
        assert_eq!(action("/board/press/1/1", &[]), Some(Action::StartCue(held_id)));
        assert_eq!(action("/board/press/stings/1", &on), Some(Action::StartCue(held_id)));
        // Who sends the press and the end of it knows what the press started.
        let Some(Incoming::Press(held, _)) = incoming(&show, "/board/press/Stings/1", &on) else { panic!() };
        assert_eq!(let_go("/board/press/stings/1"), Some(Incoming::LetGo(held)));
        assert_eq!(action("/board/press/1/7", &on), Some(Action::StartCue(listed)), "row by row, 5 columns");
        assert_eq!(action("/board/press/1/2", &on), None, "an empty cell");
        assert_eq!(action("/board/press/1/3", &on), Some(Action::Go), "an action button");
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
        // One named as the other's id: which one is meant is settled here, the runner goes by the id alone.
        show.stopwatches.push(Stopwatch { id: "w2".into(), name: "w1".into(), countdown: None });
        for (name, id) in [("öffnung", "w1"), ("W1", "w2"), ("w2", "w2")] {
            let start = Control::Stopwatch { watch: id.into(), action: StopwatchAction::Start };
            let address = format!("/stopwatch/{name}/start");
            assert_eq!(incoming(&show, &address, &[]), Some(Incoming::Control(start)), "{name}");
        }
        assert!(incoming(&show, "/stopwatch/W2/start", &[]).is_none());
    }

    /// Every kind of address of an effect with right, wrong and missing arguments.
    #[test]
    fn maps_the_addresses_of_effects() {
        let show = show_with(&["1"]);
        let cue = show.cues[0].id;
        let (f, i) = (OscType::Float, OscType::Int);
        let of = |kind, number, to, fade| {
            Some(Control::CueEffect { cue, effect: EffectRef { kind, number }, to, fade })
        };
        let value = |value, to, relative| EffectTo::Value { value, to, relative };
        use EffectType::*;
        let gain = |band, to| value(EffectValue::BandGain { band }, to, false);
        let cases = [
            ("eq", vec![i(0)], of(Eq, 1, EffectTo::On(Some(false)), 0.0)),
            ("EQ", vec![OscType::Bool(true), f(2.5)], of(Eq, 1, EffectTo::On(Some(true)), 2.5)),
            ("eq", vec![], None),
            ("eq/toggle", vec![], of(Eq, 1, EffectTo::On(None), 0.0)),
            ("eq/2/toggle", vec![i(1)], of(Eq, 2, EffectTo::On(None), 0.0)),
            ("eq/toggle", vec![i(0)], None),
            ("eq/band/3/gain", vec![i(-6)], of(Eq, 1, gain(3, -6.0), 0.0)),
            ("eq/2/band/1/gain/live", vec![i(-6), i(4)], of(Eq, 2, gain(1, -6.0), 4.0)),
            ("eq/band/9/gain", vec![i(-6)], None),
            ("eq/band/1/shape", vec![i(1)], None),
            ("eq/gain", vec![i(-6)], None),
            ("reverb/wet", vec![i(40)], of(Reverb, 1, value(EffectValue::Wet, 0.4, false), 0.0)),
            ("reverb/decay/+", vec![f(0.5)], of(Reverb, 1, value(EffectValue::Decay, 0.5, true), 0.0)),
            ("reverb/preDelay", vec![f(0.0)], of(Reverb, 1, value(EffectValue::PreDelay, 0.0, false), 0.0)),
            ("reverb/ratio", vec![f(2.0)], None),
            ("reverb/wet", vec![], None),
            ("lofi/drive", vec![i(40), f(2.0)], of(Lofi, 1, value(EffectValue::Drive, 0.4, false), 2.0)),
            ("lofi/bitDepth", vec![i(8)], of(Lofi, 1, value(EffectValue::BitDepth, 8.0, false), 0.0)),
            (
                "lofi/sample-rate/+",
                vec![i(500)],
                of(Lofi, 1, value(EffectValue::SampleRate, 500.0, true), 0.0),
            ),
            ("gate/range", vec![i(-20)], of(Gate, 1, value(EffectValue::Range, -20.0, false), 0.0)),
            (
                "gate/2/range",
                vec![OscType::String("-inf".into()), f(1.0)],
                of(Gate, 2, value(EffectValue::Range, f64::NEG_INFINITY, false), 1.0),
            ),
            ("gate/range/+", vec![OscType::String("-inf".into())], None),
            ("gate/threshold", vec![OscType::String("-inf".into())], None),
            ("stereo/width", vec![i(150), f(2.0)], of(Stereo, 1, value(EffectValue::Width, 1.5, false), 2.0)),
            ("stereo/swap", vec![i(1)], None),
            ("gate/hold", vec![f(0.5)], of(Gate, 1, value(EffectValue::Hold, 0.5, false), 0.0)),
            ("limiter/ceiling/-", vec![i(3)], of(Limiter, 1, value(EffectValue::Ceiling, -3.0, true), 0.0)),
            ("delay/ping-pong", vec![i(1)], None),
            ("compressor/side-chain", vec![OscType::String("Main".into())], None),
        ];
        for (verb, args, does) in cases {
            let address = format!("/cue/1/{verb}");
            assert_eq!(incoming(&show, &address, &args), does.map(Incoming::Control), "{address} {args:?}");
        }
    }

    /// Every address of a bus with right, wrong and missing arguments.
    #[test]
    fn maps_the_addresses_of_busses() {
        let mut show = show_with(&["1"]);
        show.busses.push(jq_show::Bus::new("b2", "Große Bühne"));
        let (f, i) = (OscType::Float, OscType::Int);
        let text = |text: &str| OscType::String(text.into());
        let bus = || "b2".to_owned();
        let level = |db, fade, relative| Some(Control::BusLevel { bus: bus(), db, fade, relative });
        let mute = |muted| Some(Control::BusMute { bus: bus(), muted });
        let reset = || Some(Control::BusReset { bus: Some(bus()) });
        let reverb = EffectRef { kind: EffectType::Reverb, number: 2 };
        let moved = |to, fade| Some(Control::BusEffect { bus: bus(), effect: reverb, to, fade });
        let effect = |on| moved(EffectTo::On(on), 0.0);
        let wet = |to, fade, relative| moved(EffectTo::Value { value: EffectValue::Wet, to, relative }, fade);
        let cases = [
            ("volume", vec![f(-6.0)], level(-6.0, 0.0, false)),
            ("volume", vec![i(0), f(2.5)], level(0.0, 2.5, false)),
            ("volume", vec![i(-3), i(-1)], level(-3.0, 0.0, false)),
            ("volume", vec![text("-inf"), i(2)], level(f64::NEG_INFINITY, 2.0, false)),
            ("volume", vec![], None),
            ("volume", vec![text("loud")], None),
            ("volume", vec![OscType::Bool(true)], None),
            ("volume", vec![f(f32::INFINITY)], None),
            ("Volume", vec![i(1)], level(1.0, 0.0, false)),
            ("volume/+", vec![f(3.0)], level(3.0, 0.0, true)),
            ("volume/relative", vec![f(-3.0)], level(-3.0, 0.0, true)),
            ("volume/-", vec![i(3), i(2)], level(-3.0, 2.0, true)),
            ("volume/-", vec![], None),
            ("volume/+", vec![text("-inf")], None),
            ("volume/+/1.5", vec![], level(1.5, 0.0, true)),
            ("volume/-/1.5", vec![i(1)], level(-1.5, 0.0, true)),
            ("volume/-/1.5", vec![i(0)], None),
            ("volume/+/loud", vec![], None),
            ("volume/up", vec![i(1)], None),
            ("mute", vec![i(1)], mute(Some(true))),
            ("mute", vec![i(0)], mute(Some(false))),
            ("mute", vec![OscType::Bool(false)], mute(Some(false))),
            ("mute", vec![], None),
            ("mute", vec![text("on")], None),
            ("mute/toggle", vec![], mute(None)),
            ("mute/toggle", vec![f(1.0)], mute(None)),
            ("mute/toggle", vec![f(0.0)], None),
            ("reset", vec![], reset()),
            ("reset", vec![i(1)], reset()),
            ("reset", vec![i(0)], None),
            ("reset/all", vec![], None),
            ("pan", vec![i(0)], None),
            ("", vec![i(1)], None),
            ("reverb/2/wet", vec![i(40), i(3)], wet(0.4, 3.0, false)),
            ("reverb/2/wet/+/10", vec![i(1)], wet(0.1, 0.0, true)),
            ("reverb/2/toggle", vec![], effect(None)),
            ("reverb/2", vec![i(0)], effect(Some(false))),
        ];
        for (verb, args, does) in cases {
            for name in ["große bühne", "GROSSE BÜHNE", "b2"] {
                // Only the name in any case, not in another spelling.
                let does = does.clone().filter(|_| name != "GROSSE BÜHNE").map(Incoming::Control);
                let address = format!("/bus/{name}/{verb}");
                assert_eq!(incoming(&show, &address, &args), does, "{address} {args:?}");
            }
        }
        for address in ["/bus", "/bus/Main", "/bus/Foyer/reset", "/bus//reset"] {
            assert_eq!(incoming(&show, address, &[i(1)]), None, "{address}");
        }
        // The name comes before the id: a main bus that has another name now is not taken for one called so.
        show.busses[0].name = "Hall".into();
        let of = |show: &Show| match incoming(show, "/bus/main/reset", &[]) {
            Some(Incoming::Control(Control::BusReset { bus })) => bus.unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(of(&show), "main", "still by its id");
        show.busses.push(jq_show::Bus::new("b3", "Main"));
        show.busses.push(jq_show::Bus::new("b4", "main"));
        assert_eq!(of(&show), "b3", "the first of that name");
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
    fn sends_to_an_address_and_a_name() {
        let desk = UdpSocket::bind("127.0.0.1:0").unwrap();
        desk.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let port = desk.local_addr().unwrap().port();
        let out = UdpOut::new().unwrap();
        let packet = encode(&OscMessage { address: "/go".into(), args: vec![] }).unwrap();
        // A name is looked up off the show thread, then sent from there.
        for host in ["127.0.0.1", "localhost"] {
            out.send(&format!("{host}:{port}"), &packet).unwrap();
            let mut received = [0; 64];
            let len = desk.recv(&mut received).expect("packet arrives");
            assert_eq!(received[..len], packet, "{host}");
        }
    }

    /// Whatever an OSC cue of this program sends to its own port is not taken, by whichever address; what others on this
    /// computer send is.
    #[test]
    fn the_listener_takes_nothing_from_its_own_program() {
        let (tx, rx) = mpsc::channel();
        let listener = OscListener::start(0, None, move |received| {
            tx.send(match received {
                Received::Packet(packet) => Some(packet.to_vec()),
                Received::Own => None,
            })
            .unwrap();
        })
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(60)).expect("packet arrives");
        let packet = encode(&OscMessage { address: "/go".into(), args: vec![] }).unwrap();
        let out = UdpOut::new().unwrap();
        for host in ["127.0.0.1", "localhost"] {
            out.send(&format!("{host}:{}", listener.port()), &packet).unwrap();
            assert_eq!(next(), None, "{host}");
        }
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        other.send_to(&packet, ("127.0.0.1", listener.port())).unwrap();
        assert_eq!(next(), Some(packet));
    }

    /// Packets broken in any way, text and what is asked for with any arguments: nothing panics, and what is typed for
    /// arguments means them again.
    #[test]
    fn noise_is_harmless() {
        let mut rng = fastrand::Rng::with_seed(1);
        let show = show_with(&["1", "2", "2.5", "10", "[", "ä", "x*"]);
        let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
        let named = Named { playhead: Some(ids[0]), active: &|| ids.clone(), selected: Some(&ids) };
        let floats =
            [0.0, -0.0, 1.0, 0.1, f32::MAX, f32::MIN, f32::MIN_POSITIVE, f32::NAN, f32::INFINITY, 16777217.0];
        let texts = [
            "",
            " ",
            "1",
            "-1,5",
            "a b",
            "\"",
            "\\",
            "a\\\"b",
            "\n",
            "ä\u{202f}",
            "inf",
            "-inf",
            ".",
            "1e5",
            "[1-",
            "*",
        ];
        let words = [
            "cue", "2*", "[1-3]", "volume", "+", "flag", "eq", "band", "9", "go", "", "bus", "main", "%",
            "?*?*?*x",
        ];
        for round in 0..30_000 {
            let mut args = Vec::new();
            for _ in 0..rng.usize(..4) {
                args.push(match rng.usize(..5) {
                    0 => OscType::Int(rng.i32(..)),
                    1 => OscType::Float(floats[rng.usize(..floats.len())]),
                    2 => OscType::Array(rosc::OscArray { content: vec![OscType::Bool(true), OscType::Nil] }),
                    3 => OscType::Blob(vec![1; rng.usize(..9)]),
                    _ => OscType::String(texts[rng.usize(..texts.len())].into()),
                });
            }
            let path = (0..rng.usize(1..6)).map(|_| words[rng.usize(..words.len())]);
            let addr = format!("/{}", path.collect::<Vec<_>>().join("/"));
            super::incoming(&show, &named, &addr, &args);
            let typed: Vec<OscArg> = args
                .iter()
                .filter_map(|arg| match arg {
                    OscType::Int(int) => Some(OscArg::Int(*int)),
                    OscType::Float(float) if float.is_finite() => Some(OscArg::Float(*float)),
                    OscType::String(text) => Some(OscArg::String(text.clone())),
                    _ => None,
                })
                .collect();
            assert_eq!(typed_args(&args_text(&typed)), typed, "{}", args_text(&typed));

            let message = OscPacket::Message(rosc::OscMessage { addr, args });
            let timetag = rosc::OscTime { seconds: 0, fractional: 1 };
            let bundle =
                OscPacket::Bundle(rosc::OscBundle { timetag, content: vec![message.clone(), message] });
            let mut bytes = rosc::encoder::encode(&bundle).unwrap();
            assert_eq!(decode(&bytes).len(), 2);
            for _ in 0..rng.usize(1..4) {
                let at = rng.usize(..bytes.len());
                match rng.usize(..4) {
                    0 => bytes.truncate(at.max(1)),
                    1 => bytes.insert(at, rng.u8(..)),
                    2 => bytes[at] = [0, 0xff, 0x7f, b'[', b']', b',', b'b'][rng.usize(..7)],
                    _ => bytes[at] = rng.u8(..),
                }
            }
            for (address, args) in decode(&bytes).iter().chain(&decode_text(&bytes[round % bytes.len()..])) {
                super::incoming(&show, &named, address, args);
            }
        }
    }
}
