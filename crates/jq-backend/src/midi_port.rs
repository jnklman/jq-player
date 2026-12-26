//! A MIDI port that is kept open: a device that goes (a cable, a USB hub) is noticed, and connected again when it is
//! back. This runs on the thread of the port, as a driver may hang; the MIDI input has one here, the output its own
//! (`midi_out`).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use jq_i18n::Detail;
use jq_midi::{InputPorts, MidiIn};

/// How often it looks whether the port is there: a device plugged in anew must not be back in between.
pub(crate) const LOOK: Duration = Duration::from_millis(250);
/// A port that is there but does not open (another program has it) is tried again this often.
const RETRY: Duration = Duration::from_secs(2);
/// How long a port waits for the one before to be closed (it may be the same
/// one, which most drivers open only once); a hanging one is left to itself.
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// What becomes of a port.
#[derive(Clone, Debug, PartialEq)]
pub enum PortNews {
    /// Open, by this name.
    Open(String),
    /// Its device is gone.
    Lost(String),
    /// It could not be opened, and is tried again.
    Failed(Detail),
}

/// The port of one kind on this computer.
pub(crate) trait Ports {
    type Port;
    /// Opens the one wanted, with its name.
    fn open(&mut self) -> Result<(String, Self::Port), Detail>;
    /// The names of those there are.
    fn names(&mut self) -> Result<Vec<String>, Detail>;
}

/// The port `wanted`, for as long as it is wanted.
pub(crate) struct Kept<P: Ports> {
    ports: P,
    wanted: String,
    port: Result<(String, P::Port), Detail>,
    news: Sender<PortNews>,
    looked: Instant,
    tried: Instant,
}

impl<P: Ports> Kept<P> {
    pub(crate) fn open(mut ports: P, wanted: &str, news: Sender<PortNews>) -> Self {
        let port = ports.open();
        let _ = news.send(match &port {
            Ok((name, _)) => PortNews::Open(name.clone()),
            Err(e) => PortNews::Failed(e.clone()),
        });
        let now = Instant::now();
        Self { ports, wanted: wanted.to_owned(), port, news, looked: now, tried: now }
    }

    /// The port, or why there is none.
    pub(crate) fn port(&mut self) -> Result<&mut P::Port, Detail> {
        self.port.as_mut().map(|(_, port)| port).map_err(|e| e.clone())
    }

    /// Looks after the port, if it is time to.
    pub(crate) fn look(&mut self, now: Instant) {
        if now.saturating_duration_since(self.looked) < LOOK {
            return;
        }
        self.looked = now;
        // (Not being able to look says nothing about the port.)
        let Ok(names) = self.ports.names() else { return };
        match &self.port {
            Ok((name, _)) if !names.contains(name) => {
                let name = name.clone();
                self.port = Err(Detail::MidiPortGone { name: name.clone() });
                let _ = self.news.send(PortNews::Lost(name));
            }
            Ok(_) => {}
            Err(before) => {
                let gone = matches!(before, Detail::MidiPortGone { .. });
                let due = gone || now.saturating_duration_since(self.tried) >= RETRY;
                if !due || !jq_midi::is_there(&names, &self.wanted) {
                    return;
                }
                self.tried = now;
                let port = self.ports.open();
                match &port {
                    Ok((name, _)) => drop(self.news.send(PortNews::Open(name.clone()))),
                    Err(e) if e != before => drop(self.news.send(PortNews::Failed(e.clone()))),
                    Err(_) => {}
                }
                self.port = port;
            }
        }
    }
}

/// Lets a port be opened once the one before it is closed. Its last sender goes with the port.
pub(crate) struct Turns(Mutex<Option<Receiver<()>>>);

impl Turns {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// The one before, to [`wait`] for on the port's thread, and what to drop there after the port.
    pub(crate) fn next(&self) -> (Option<Receiver<()>>, Sender<()>) {
        let (closing, closed) = mpsc::channel();
        (self.0.lock().unwrap_or_else(PoisonError::into_inner).replace(closed), closing)
    }
}

pub(crate) fn wait(before: Option<Receiver<()>>) {
    if let Some(before) = before {
        let _ = before.recv_timeout(CLOSE_WAIT);
    }
}

/// The MIDI input. Once dropped, its thread closes the port and ends; nothing waits for it.
pub struct MidiInput {
    _wanted: Sender<()>,
}

impl MidiInput {
    /// Keeps the input port `wanted` open; each message of it goes to `on_message`.
    pub fn connect(
        wanted: &str,
        on_message: impl Fn(&[u8]) + Clone + Send + 'static,
    ) -> (Self, Receiver<PortNews>) {
        static TURNS: Turns = Turns::new();
        let name = wanted.to_owned();
        let ports = move || Inputs { wanted: name, on_message, list: None };
        Self::start(wanted, ports, TURNS.next())
    }

    /// One without a port, for what the news of one do.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self { _wanted: mpsc::channel().0 }
    }

    fn start<P: Ports>(
        wanted: &str,
        ports: impl FnOnce() -> P + Send + 'static,
        (before, closing): (Option<Receiver<()>>, Sender<()>),
    ) -> (Self, Receiver<PortNews>) {
        let (news, told) = mpsc::channel();
        let (keep, wanted_still) = mpsc::channel::<()>();
        let (wanted, failed) = (wanted.to_owned(), news.clone());
        let spawned = std::thread::Builder::new().name("jq-midi-in".into()).spawn(move || {
            // Dropped last, after the port.
            let _closing = closing;
            wait(before);
            let mut port = Kept::open(ports(), &wanted, news);
            while wanted_still.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                port.look(Instant::now());
            }
        });
        if let Err(e) = spawned {
            let _ = failed.send(PortNews::Failed(Detail::MidiUnavailable { error: e.to_string() }));
        }
        (Self { _wanted: keep }, told)
    }
}

struct Inputs<F> {
    wanted: String,
    on_message: F,
    list: Option<InputPorts>,
}

impl<F: Fn(&[u8]) + Clone + Send + 'static> Ports for Inputs<F> {
    type Port = MidiIn;

    fn open(&mut self) -> Result<(String, MidiIn), Detail> {
        let port = MidiIn::connect(&self.wanted, self.on_message.clone())?;
        Ok((port.name().to_owned(), port))
    }

    fn names(&mut self) -> Result<Vec<String>, Detail> {
        let list = match self.list.take() {
            Some(list) => list,
            None => InputPorts::new()?,
        };
        Ok(self.list.insert(list).names())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;

    /// The names there are, whether they open, and how often one was opened and closed.
    #[derive(Default)]
    pub(crate) struct Desk {
        pub(crate) names: Vec<&'static str>,
        busy: bool,
        opened: usize,
        closed: usize,
    }

    pub(crate) struct Fake(Arc<Mutex<Desk>>);
    pub(crate) struct Opened(Arc<Mutex<Desk>>);

    impl Drop for Opened {
        fn drop(&mut self) {
            self.0.lock().unwrap().closed += 1;
        }
    }

    impl Ports for Fake {
        type Port = Opened;

        fn open(&mut self) -> Result<(String, Opened), Detail> {
            let mut desk = self.0.lock().unwrap();
            if desk.busy {
                return Err("busy".into());
            }
            let name = desk.names.first().ok_or(Detail::MidiNoInput { name: "Pad".into() })?.to_string();
            desk.opened += 1;
            Ok((name, Opened(self.0.clone())))
        }

        fn names(&mut self) -> Result<Vec<String>, Detail> {
            Ok(self.0.lock().unwrap().names.iter().map(|name| name.to_string()).collect())
        }
    }

    #[test]
    fn a_port_that_goes_is_told_and_opened_again_when_it_is_back() {
        let desk = Arc::new(Mutex::new(Desk { names: vec!["Pad 28:0"], ..Desk::default() }));
        let (news, told) = mpsc::channel();
        let mut port = Kept::open(Fake(desk.clone()), "Pad 28:0", news);
        let mut now = Instant::now();
        let mut look = |port: &mut Kept<Fake>| {
            now += LOOK;
            port.look(now);
            told.try_iter().collect::<Vec<_>>()
        };
        assert_eq!(look(&mut port), [PortNews::Open("Pad 28:0".into())]);
        assert_eq!(look(&mut port), []);

        desk.lock().unwrap().names = vec!["Organ"];
        assert_eq!(look(&mut port), [PortNews::Lost("Pad 28:0".into())]);
        assert!(port.port().is_err() && desk.lock().unwrap().closed == 1);
        assert_eq!(look(&mut port), [], "another device is not taken for it");

        desk.lock().unwrap().names = vec!["Pad 32:0"];
        assert_eq!(look(&mut port), [PortNews::Open("Pad 32:0".into())], "ALSA gave it another address");
        assert!(port.port().is_ok());
    }

    #[test]
    fn a_port_that_does_not_open_is_tried_again_and_told_once() {
        let desk = Arc::new(Mutex::new(Desk { names: vec!["Pad"], busy: true, ..Desk::default() }));
        let (news, told) = mpsc::channel();
        let mut port = Kept::open(Fake(desk.clone()), "Pad", news);
        let start = Instant::now();
        for i in 1..20 {
            port.look(start + LOOK * i);
        }
        assert_eq!(told.try_iter().collect::<Vec<_>>(), [PortNews::Failed("busy".into())]);
        desk.lock().unwrap().busy = false;
        port.look(start + LOOK * 20 + RETRY);
        assert_eq!(told.try_iter().collect::<Vec<_>>(), [PortNews::Open("Pad".into())]);
    }

    #[test]
    fn an_input_no_longer_wanted_is_closed_before_the_next_opens() {
        let desk = Arc::new(Mutex::new(Desk { names: vec!["Pad"], ..Desk::default() }));
        let turns = Turns::new();
        for i in 1..=3 {
            let ports = desk.clone();
            let (input, told) = MidiInput::start("Pad", move || Fake(ports), turns.next());
            assert_eq!(told.recv().unwrap(), PortNews::Open("Pad".into()));
            let now = desk.lock().unwrap();
            assert_eq!((now.opened, now.closed), (i, i - 1));
            drop(now);
            drop(input);
        }
    }
}
