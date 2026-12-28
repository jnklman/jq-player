//! How two sides get to know each other on a new connection.
//!
//! 1. Both say in the clear which version of the program they are. If the versions differ, that is all.
//! 2. To pair, they agree on a passing key from the short code, by SPAKE2: whoever listens in or pretends to be one of
//!    them has a single guess per attempt and nothing to try codes on afterwards.
//! 3. A Noise handshake (`NNpsk0`) with the stored key, or the passing one, which only succeeds if it is the same on
//!    both sides, and gives each connection keys of its own.
//! 4. Encrypted, both say who they are and what the connection is for. When pairing, the listening side sends the new
//!    key.
//!
//! The form of step 1 must never change, or versions could not tell each other apart.

use std::io::{self, ErrorKind};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use snow::{HandshakeState, StatelessTransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::error::{PairingError, Refusal};
use crate::record::{decode, encode};
use crate::shared::Shared;
use crate::wire::{Greeting, Opener, Sealer};
use crate::{Event, Hello, Key, Payload, Peer};

const MAGIC: &[u8; 4] = b"jQL1";
const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const MAX_VERSION: usize = 64;
/// Longest frame of a handshake.
const MAX_GREETING: usize = 2048;
/// Longest name of a machine, in characters.
const MAX_NAME: usize = 64;

const TO_CONNECT: u8 = 0;
const TO_PAIR: u8 = 1;

/// The listening side's answer in the clear, the first byte of its frame.
const GO_ON: u8 = 0;
const NOT_PAIRED: u8 = 1;
const WRONG_KEY: u8 = 2;
const NOT_OPEN: u8 = 3;
/// Followed by how many attempts are left.
const WRONG_CODE: u8 = 4;

/// What a connection is for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Purpose {
    Control,
    /// Files, beside the control connection with this session.
    Files([u8; 16]),
    Pair,
}

#[derive(Serialize, Deserialize)]
struct Opening {
    hello: Hello,
    purpose: Purpose,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Welcome { hello: Hello, session: [u8; 16], key: Option<Key> },
    Refused(Refusal),
}

/// Why there is no connection.
#[derive(Debug)]
pub(crate) enum Failure {
    Refused(Refusal),
    Pairing(PairingError),
    Io(io::Error),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn broken() -> Failure {
    Failure::Io(ErrorKind::InvalidData.into())
}

/// A connection whose peer has shown that it has the key.
pub(crate) struct Known {
    pub greeting: Greeting,
    noise: StatelessTransportState,
    sent: u64,
    received: u64,
}

impl Known {
    fn new(greeting: Greeting, noise: HandshakeState) -> Result<Self, Failure> {
        let noise = noise.into_stateless_transport_mode().map_err(|_| broken())?;
        Ok(Self { greeting, noise, sent: 0, received: 0 })
    }

    fn send<T: Serialize>(&mut self, value: &T) -> Result<(), Failure> {
        let plain = encode(value).ok_or_else(broken)?;
        let mut frame = vec![0; plain.len() + 16];
        let length = self.noise.write_message(self.sent, &plain, &mut frame).map_err(|_| broken())?;
        self.sent += 1;
        Ok(self.greeting.send_frame(&frame[..length])?)
    }

    fn receive<T: Payload>(&mut self) -> Result<T, Failure> {
        let frame = self.greeting.read_frame(MAX_GREETING)?;
        let mut plain = vec![0; frame.len()];
        let length = self.noise.read_message(self.received, &frame, &mut plain).map_err(|_| broken())?;
        self.received += 1;
        decode(&plain[..length]).ok_or_else(broken)
    }

    /// Both ends, for the threads of the connection. (Each side has sent one record so far, but when pairing.)
    pub fn split(self, patience: Option<Duration>) -> io::Result<(Sealer, Opener)> {
        self.greeting.split(self.noise, 1, patience)
    }
}

/// Cuts what a peer says of itself to what can be shown.
fn tidy(mut hello: Hello) -> Hello {
    hello.name = tidy_name(&hello.name);
    hello
}

/// What is shown of a name that a peer gives.
pub fn tidy_name(name: &str) -> String {
    name.chars().filter(|letter| !letter.is_control()).take(MAX_NAME).collect()
}

/// This side's own, short enough to be sent.
pub(crate) fn own_version(version: &str) -> &str {
    let mut end = version.len().min(MAX_VERSION);
    while !version.is_char_boundary(end) {
        end -= 1;
    }
    &version[..end]
}

/// Step 1. Gives what the connecting side wants, and what both have said, to which the handshake is bound.
fn compare_versions(
    greeting: &mut Greeting,
    version: &str,
    purpose: u8,
    listening: bool,
) -> Result<(u8, Vec<u8>), Failure> {
    let version = own_version(version);
    let mut own = MAGIC.to_vec();
    own.push(purpose);
    own.push(version.len() as u8);
    own.extend(version.as_bytes());
    greeting.send(&own)?;
    let mut head = [0; 6];
    greeting.read(&mut head)?;
    let length = usize::from(head[5]);
    if head[..4] != *MAGIC || length > MAX_VERSION {
        return Err(broken());
    }
    let mut theirs = vec![0; length];
    greeting.read(&mut theirs)?;
    if theirs != version.as_bytes() {
        let theirs = tidy_name(&String::from_utf8_lossy(&theirs));
        return Err(Failure::Refused(Refusal::Version { theirs }));
    }
    let their_side = [&head[..], &theirs].concat();
    let both = if listening { [their_side, own].concat() } else { [own, their_side].concat() };
    Ok((head[4], both))
}

fn noise(key: &[u8; 32], prologue: &[u8], listening: bool) -> Result<HandshakeState, Failure> {
    let build = || {
        let builder = snow::Builder::new(PATTERN.parse()?).psk(0, key)?.prologue(prologue)?;
        if listening { builder.build_responder() } else { builder.build_initiator() }
    };
    build().map_err(|_| broken())
}

fn passing_key(state: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<[u8; 32], Failure> {
    let key = state.finish(theirs).map_err(|_| broken())?;
    key.try_into().map_err(|_| broken())
}

fn sides() -> (Identity, Identity) {
    (Identity::new(b"jq-player connecting"), Identity::new(b"jq-player listening"))
}

/// The connecting side's part of steps 1 to 3.
fn open(
    mut greeting: Greeting,
    version: &str,
    key: impl FnOnce(&mut Greeting) -> Result<[u8; 32], Failure>,
    purpose: u8,
) -> Result<Known, Failure> {
    let (_, prologue) = compare_versions(&mut greeting, version, purpose, false)?;
    let key = key(&mut greeting)?;
    let mut noise = noise(&key, &prologue, false)?;
    let mut buffer = vec![0; MAX_GREETING];
    let length = noise.write_message(&[], &mut buffer).map_err(|_| broken())?;
    greeting.send_frame(&buffer[..length])?;
    let answer = listeners_answer(&mut greeting)?;
    noise.read_message(&answer, &mut buffer).map_err(|_| broken())?;
    Known::new(greeting, noise)
}

/// What comes after [`GO_ON`].
fn listeners_answer(greeting: &mut Greeting) -> Result<Vec<u8>, Failure> {
    let mut frame = greeting.read_frame(MAX_GREETING)?;
    let kind = *frame.first().ok_or_else(broken)?;
    Err(match kind {
        GO_ON => return Ok(frame.split_off(1)),
        NOT_PAIRED => Failure::Refused(Refusal::NotPaired),
        WRONG_KEY => Failure::Refused(Refusal::WrongKey),
        NOT_OPEN => Failure::Pairing(PairingError::NotOpen),
        WRONG_CODE => {
            let left = u32::from(frame.get(1).copied().unwrap_or_default());
            Failure::Pairing(PairingError::WrongCode { left })
        }
        _ => broken(),
    })
}

/// Connects for control or files: the listening side and the session's id.
pub(crate) fn connect(
    greeting: Greeting,
    version: &str,
    key: &Key,
    hello: Hello,
    purpose: Purpose,
) -> Result<(Known, Hello, [u8; 16]), Failure> {
    let mut known = open(greeting, version, |_| Ok(key.0), TO_CONNECT)?;
    known.send(&Opening { hello, purpose })?;
    match known.receive()? {
        Answer::Welcome { hello, session, .. } => Ok((known, tidy(hello), session)),
        Answer::Refused(why) => Err(Failure::Refused(why)),
    }
}

/// Pairs with the listening side by the code it shows.
pub(crate) fn pair(
    greeting: Greeting,
    version: &str,
    code: &str,
    hello: Hello,
) -> Result<(Key, Hello), Failure> {
    let agree = |greeting: &mut Greeting| {
        let (connecting, listening) = sides();
        let (state, own) = Spake2::<Ed25519Group>::start_a(&Password::new(code), &connecting, &listening);
        greeting.send_frame(&own)?;
        let theirs = listeners_answer(greeting)?;
        passing_key(state, &theirs)
    };
    let own_machine = hello.machine.clone();
    let mut known = open(greeting, version, agree, TO_PAIR)?;
    known.send(&Opening { hello, purpose: Purpose::Pair })?;
    let (hello, key) = match known.receive()? {
        Answer::Welcome { hello, key: Some(key), .. } => (tidy(hello), key),
        Answer::Refused(why) => return Err(Failure::Refused(why)),
        Answer::Welcome { .. } => return Err(broken()),
    };
    if hello.machine == own_machine {
        return Err(Failure::Refused(Refusal::SameMachine));
    }
    // The listening side keeps the key once it knows that it is here, and this one once that is said.
    known.send(&())?;
    known.receive::<()>()?;
    Ok((key, hello))
}

/// A peer with the right key on the listening side, to be answered with [`welcome`] or [`refuse`].
pub(crate) struct Asked {
    pub known: Known,
    pub hello: Hello,
    pub purpose: Purpose,
}

/// The listening side of all this, up to the answer. `None` if it was a pairing, which
/// [`State::paired`](crate::state::State::paired) tells of.
pub(crate) fn accept<M: Payload, B: Payload + Clone>(
    mut greeting: Greeting,
    shared: &Shared<M, B>,
) -> Result<Option<Asked>, Failure> {
    let version = shared.lock().version.clone();
    let compared = compare_versions(&mut greeting, &version, TO_CONNECT, true);
    let (purpose, prologue) = match compared {
        Err(Failure::Refused(why)) => {
            greeting.end();
            return Err(Failure::Refused(why));
        }
        other => other?,
    };
    let turn_away = |mut greeting: Greeting, answer: &[u8], failure: Failure| {
        let _ = greeting.send_frame(answer);
        greeting.end();
        Err(failure)
    };
    let mut buffer = vec![0; MAX_GREETING];
    match purpose {
        TO_CONNECT => {
            let first = greeting.read_frame(MAX_GREETING)?;
            let Some(key) = shared.lock().key.clone() else {
                return turn_away(greeting, &[NOT_PAIRED], Failure::Refused(Refusal::NotPaired));
            };
            let mut noise = noise(&key.0, &prologue, true)?;
            if noise.read_message(&first, &mut buffer).is_err() {
                return turn_away(greeting, &[WRONG_KEY], Failure::Refused(Refusal::WrongKey));
            }
            let mut known = finish(greeting, noise, buffer)?;
            let Opening { hello, purpose } = known.receive()?;
            if purpose == Purpose::Pair {
                return Err(broken());
            }
            Ok(Some(Asked { known, hello: tidy(hello), purpose }))
        }
        TO_PAIR => {
            let theirs = greeting.read_frame(MAX_GREETING)?;
            let Some(code) = shared.lock().code.as_ref().map(|code| code.digits.clone()) else {
                return turn_away(greeting, &[NOT_OPEN], Failure::Pairing(PairingError::NotOpen));
            };
            let (connecting, listening) = sides();
            let (state, own) =
                Spake2::<Ed25519Group>::start_b(&Password::new(&code), &connecting, &listening);
            greeting.send_frame(&[&[GO_ON], &own[..]].concat())?;
            let passing = passing_key(state, &theirs)?;
            let first = greeting.read_frame(MAX_GREETING)?;
            let mut noise = noise(&passing, &prologue, true)?;
            let right = noise.read_message(&first, &mut buffer).is_ok();
            // Counted here, however many try at once: until it is, nobody knows whether the code was right.
            if let Err(error) = shared.with(|state| state.code_tried(&code, right)) {
                let answer = match error {
                    PairingError::WrongCode { left } => vec![WRONG_CODE, left as u8],
                    _ => vec![NOT_OPEN],
                };
                return turn_away(greeting, &answer, Failure::Pairing(error));
            }
            let given = give_key(finish(greeting, noise, buffer)?, shared);
            given.map(|()| None).inspect_err(|_| {
                shared.with(|state| state.tell(Event::PairingFailed(PairingError::Cut)));
            })
        }
        _ => Err(broken()),
    }
}

/// The listening side's end of the Noise handshake.
fn finish(mut greeting: Greeting, mut noise: HandshakeState, mut buffer: Vec<u8>) -> Result<Known, Failure> {
    let length = noise.write_message(&[], &mut buffer[1..]).map_err(|_| broken())?;
    buffer[0] = GO_ON;
    greeting.send_frame(&buffer[..=length])?;
    Known::new(greeting, noise)
}

fn give_key<M, B>(mut known: Known, shared: &Shared<M, B>) -> Result<(), Failure> {
    let opening: Opening = known.receive()?;
    let own = shared.lock().hello.clone();
    if own.machine == opening.hello.machine {
        let _ = known.send(&Answer::Refused(Refusal::SameMachine));
        known.greeting.end();
        return Err(Failure::Refused(Refusal::SameMachine));
    }
    let key = Key::random();
    known.send(&Answer::Welcome { hello: own, session: [0; 16], key: Some(key.clone()) })?;
    known.receive::<()>()?;
    let peer = Peer { hello: tidy(opening.hello), address: address_of(&known.greeting) };
    // In use before the other side hears that it is, as it connects at once.
    shared.with(|state| state.paired(key, peer));
    let _ = known.send(&());
    known.greeting.end();
    Ok(())
}

pub(crate) fn address_of(greeting: &Greeting) -> String {
    greeting.stream.peer_addr().map(|address| address.ip().to_string()).unwrap_or_default()
}

pub(crate) fn welcome(known: &mut Known, hello: Hello, session: [u8; 16]) -> Result<(), Failure> {
    known.send(&Answer::Welcome { hello, session, key: None })
}

pub(crate) fn refuse(mut known: Known, why: Refusal) {
    let _ = known.send(&Answer::Refused(why));
    known.greeting.end();
}
