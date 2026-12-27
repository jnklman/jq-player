//! Finding the listening sides on the network: a question by UDP broadcast on every IPv4 interface, which each answers
//! to whoever asked. What is found is only what a machine says of itself; pairing shows who it is.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::handshake::{own_version, tidy_name};
use crate::key::random;
use crate::net::spawn;
use crate::record::{decode, encode};
use crate::shared::Shared;

const QUESTION: &[u8; 4] = b"jQL?";
const ANSWER: &[u8; 4] = b"jQL!";
/// Of every question, so that no answer is longer: else this could be used to flood others.
const LENGTH: usize = 600;
const ASK_EVERY: Duration = Duration::from_secs(1);
/// Who has not answered for this long is not listed any more.
const KEPT: Duration = Duration::from_millis(3500);
const LOOK: Duration = Duration::from_millis(20);
/// Answers sent in one look, and machines listed.
const MAX_ANSWERS: usize = 8;
const MAX_FOUND: usize = 64;

#[derive(Serialize, Deserialize)]
struct Answer {
    version: String,
    machine: String,
    name: String,
    port: u16,
}

/// A listening side that has answered. One with several addresses is found at each of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub address: Ipv4Addr,
    pub port: u16,
    pub machine: String,
    pub name: String,
    pub version: String,
}

/// Answers what has been asked since the last time.
pub(crate) fn answer<M, B>(socket: &UdpSocket, shared: &Shared<M, B>, port: u16) {
    let mut question = [0; LENGTH];
    for _ in 0..MAX_ANSWERS {
        let (length, from) = match socket.recv_from(&mut question) {
            Ok(received) => received,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            // (Windows tells here that an answer has reached nobody.)
            Err(_) => continue,
        };
        if length < LENGTH || question[..4] != *QUESTION {
            continue;
        }
        let answer = {
            let state = shared.lock();
            Answer {
                version: own_version(&state.version).to_owned(),
                machine: state.hello.machine.clone(),
                name: tidy_name(&state.hello.name),
                port,
            }
        };
        let Some(answer) = encode(&answer) else { continue };
        // With the question's number, so that only an answer to it counts.
        let answer = [&ANSWER[..], &question[4..12], &answer].concat();
        if answer.len() <= LENGTH {
            let _ = socket.send_to(&answer, from);
        }
    }
}

/// Where to ask: the address to ask from, and the one to ask.
type Way = (Ipv4Addr, Ipv4Addr);

fn every_interface() -> Vec<Way> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let ways = interfaces.into_iter().filter_map(|interface| match interface.addr {
        // This machine itself, for two programs on it.
        if_addrs::IfAddr::V4(address) if address.ip.is_loopback() => Some((address.ip, address.ip)),
        if_addrs::IfAddr::V4(address) => address.broadcast.map(|broadcast| (address.ip, broadcast)),
        if_addrs::IfAddr::V6(_) => None,
    });
    ways.collect()
}

/// Looks for listening sides for as long as it exists.
pub struct Search {
    found: Arc<Mutex<Vec<(Found, Instant)>>>,
}

impl Search {
    /// Asks those listening on `port`, again and again.
    pub fn start(port: u16) -> io::Result<Self> {
        Self::over(port, every_interface)
    }

    pub(crate) fn over(port: u16, ways: impl Fn() -> Vec<Way> + Send + 'static) -> io::Result<Self> {
        let found = Arc::new(Mutex::new(Vec::new()));
        let list = Arc::downgrade(&found);
        spawn("jq-link-search", move || search(port, &ways, &list))?;
        Ok(Self { found })
    }

    /// Who has answered lately, by name.
    pub fn found(&self) -> Vec<Found> {
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        found.retain(|(_, at)| at.elapsed() < KEPT);
        let mut found: Vec<Found> = found.iter().map(|(found, _)| found.clone()).collect();
        found.sort_by(|one, other| (&one.name, one.address).cmp(&(&other.name, other.address)));
        found
    }
}

/// Ends once nobody has the list any more.
fn search(port: u16, ways: &impl Fn() -> Vec<Way>, list: &Weak<Mutex<Vec<(Found, Instant)>>>) {
    let number: [u8; 8] = random();
    let mut question = [0; LENGTH];
    question[..4].copy_from_slice(QUESTION);
    question[4..12].copy_from_slice(&number);
    let mut sockets: HashMap<Ipv4Addr, UdpSocket> = HashMap::new();
    loop {
        // Asked anew each time, as cables are plugged in meanwhile.
        let ways = ways();
        sockets.retain(|from, _| ways.iter().any(|(own, _)| own == from));
        for (from, to) in ways {
            if !sockets.contains_key(&from)
                && let Ok(socket) = open(from)
            {
                sockets.insert(from, socket);
            }
            if let Some(socket) = sockets.get(&from) {
                let _ = socket.send_to(&question, SocketAddrV4::new(to, port));
            }
        }
        let next = Instant::now() + ASK_EVERY;
        while Instant::now() < next {
            let Some(list) = list.upgrade() else { return };
            for socket in sockets.values() {
                receive(socket, &number, &list);
            }
            drop(list);
            thread::sleep(LOOK);
        }
    }
}

fn open(from: Ipv4Addr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((from, 0))?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn receive(socket: &UdpSocket, number: &[u8], list: &Mutex<Vec<(Found, Instant)>>) {
    let mut answer = [0; LENGTH];
    for _ in 0..MAX_FOUND {
        let (length, from) = match socket.recv_from(&mut answer) {
            Ok(received) => received,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            Err(_) => continue,
        };
        let IpAddr::V4(address) = from.ip() else { continue };
        if length < 12 || answer[..4] != *ANSWER || answer[4..12] != *number {
            continue;
        }
        let Some(Answer { version, machine, name, port }) = decode(&answer[12..length]) else { continue };
        let found = Found { address, port, machine, name: tidy_name(&name), version: tidy_name(&version) };
        let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
        list.retain(|(known, _)| (known.address, known.port) != (address, port));
        if list.len() < MAX_FOUND {
            list.push((found, Instant::now()));
        }
    }
}
