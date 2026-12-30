//! The MIDI output of MIDI cues, on a thread of its own: opening, sending to
//! and closing a port that hangs takes seconds, which must not hold up the
//! show thread. What goes wrong is reported a moment after the cue, as a
//! [`Notice`]. The port is kept open as the input's is (`midi_port`).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use jq_core::midi::MidiSink;
use jq_core::{CueName, Notice};
use jq_i18n::Detail;
use jq_midi::{MidiOut, OutputPorts};

use crate::backend::Reply;
use crate::midi_port::{Kept, LOOK, PortNews, Ports, Turns, wait};

/// MIDI cues waiting for the port at most; more fail at once. A working port
/// never comes near it.
const QUEUED: usize = 1024;
/// A cue that waited longer for a hanging port is not sent any more: a
/// light cue that late does more harm than none.
const TOO_LATE: Duration = Duration::from_secs(5);

enum Item {
    Cue {
        cue: CueName,
        messages: Vec<Vec<u8>>,
        at: Instant,
    },
    /// Answered once everything before it is sent.
    Flush(Reply<()>),
}

/// The way to the port's thread. Once the last clone is dropped, the thread
/// sends what is still queued, closes the port and ends; nothing waits for it.
#[derive(Clone)]
pub struct MidiOutput {
    queue: SyncSender<Item>,
    name: String,
}

impl MidiOutput {
    /// Keeps the output port `wanted` open on its thread; failed cues are told to
    /// `notices`. Cues sent before it is open wait for it.
    pub fn connect(wanted: &str, notices: Sender<Notice>) -> (Self, Receiver<PortNews>) {
        static TURNS: Turns = Turns::new();
        let name = wanted.to_owned();
        Self::start(wanted, move || Outputs { wanted: name, list: None }, TURNS.next(), notices)
    }

    fn start<P: Ports<Port: SendMessage>>(
        wanted: &str,
        ports: impl FnOnce() -> P + Send + 'static,
        (before, closing): (Option<Receiver<()>>, Sender<()>),
        notices: Sender<Notice>,
    ) -> (Self, Receiver<PortNews>) {
        let (queue, items) = mpsc::sync_channel(QUEUED);
        let (news, told) = mpsc::channel();
        let (name, failed) = (wanted.to_owned(), news.clone());
        let spawned = std::thread::Builder::new().name("jq-midi-out".into()).spawn(move || {
            // Dropped last, after the port.
            let _closing = closing;
            wait(before);
            let port = Kept::open(ports(), &name, news);
            run(&name, port, &items, &notices);
        });
        if let Err(e) = spawned {
            let _ = failed.send(PortNews::Failed(Detail::MidiUnavailable { error: e.to_string() }));
        }
        (Self { queue, name: wanted.to_owned() }, told)
    }

    /// Answers `done` once everything given so far is sent; at once (by
    /// dropping it) if the port takes nothing any more.
    pub fn flush(&self, done: Reply<()>) {
        let _ = self.queue.try_send(Item::Flush(done));
    }
}

impl MidiSink for MidiOutput {
    fn send(&mut self, cue: &CueName, messages: Vec<Vec<u8>>) -> Result<(), Detail> {
        self.queue
            .try_send(Item::Cue { cue: cue.clone(), messages, at: Instant::now() })
            .map_err(|_| Detail::MidiOutputHangs { name: self.name.clone() })
    }
}

/// What a cue's messages go through.
trait SendMessage {
    fn send(&mut self, message: &[u8]) -> Result<(), Detail>;
}

impl SendMessage for MidiOut {
    fn send(&mut self, message: &[u8]) -> Result<(), Detail> {
        MidiOut::send(self, message)
    }
}

struct Outputs {
    wanted: String,
    list: Option<OutputPorts>,
}

impl Ports for Outputs {
    type Port = MidiOut;

    fn open(&mut self) -> Result<(String, MidiOut), Detail> {
        let port = MidiOut::connect(&self.wanted)?;
        Ok((port.name().to_owned(), port))
    }

    fn names(&mut self) -> Result<Vec<String>, Detail> {
        let list = match self.list.take() {
            Some(list) => list,
            None => OutputPorts::new()?,
        };
        Ok(self.list.insert(list).names())
    }
}

/// Sends what comes to the port `name` in order, until every sender is gone; while
/// it is not open every cue fails.
fn run<P: Ports<Port: SendMessage>>(
    name: &str,
    mut port: Kept<P>,
    items: &Receiver<Item>,
    notices: &Sender<Notice>,
) {
    loop {
        let item = match items.recv_timeout(LOOK) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => {
                port.look(Instant::now());
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match item {
            Item::Cue { cue, messages, at } => {
                let sent = match port.port() {
                    Err(e) => Err(e),
                    Ok(_) if at.elapsed() > TOO_LATE => {
                        Err(Detail::MidiOutputHangs { name: name.to_owned() })
                    }
                    // The rest of a cue's messages does not follow a failed one.
                    Ok(port) => messages.iter().try_for_each(|message| port.send(message)),
                };
                if let Err(error) = sent {
                    let _ = notices.send(Notice::CueFailed { cue, item: None, error });
                }
            }
            Item::Flush(done) => {
                let _ = done.send(Ok(()));
            }
        }
        // (Also where cues come without a pause.)
        port.look(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    type Log = Arc<Mutex<Vec<u8>>>;

    fn cue(number: &str) -> CueName {
        CueName { number: number.into(), title: String::new(), trigger_of: None }
    }

    impl<F: FnMut(&[u8]) -> Result<(), Detail>> SendMessage for F {
        fn send(&mut self, message: &[u8]) -> Result<(), Detail> {
            self(message)
        }
    }

    /// The port "Desk 1", opened once.
    struct Once<F>(Option<F>);

    impl<P, F: FnOnce() -> Result<P, Detail>> Ports for Once<F> {
        type Port = P;

        fn open(&mut self) -> Result<(String, P), Detail> {
            let open = self.0.take().expect("opened once");
            Ok(("Desk 1".into(), open()?))
        }

        fn names(&mut self) -> Result<Vec<String>, Detail> {
            Ok(vec!["Desk 1".into()])
        }
    }

    type Told = Receiver<PortNews>;

    fn start_port<P: SendMessage + 'static>(
        open: impl FnOnce() -> Result<P, Detail> + Send + 'static,
        before: Option<Receiver<()>>,
        notices: Sender<Notice>,
    ) -> (MidiOutput, Told, Receiver<()>) {
        let (closing, closed) = mpsc::channel();
        let (out, told) = MidiOutput::start("Desk", move || Once(Some(open)), (before, closing), notices);
        (out, told, closed)
    }

    /// A port that notes the first byte of every message, each only after
    /// `gate` gave it a pass (or is gone); 99 fails.
    fn port(log: &Log, gate: Receiver<()>) -> impl FnMut(&[u8]) -> Result<(), Detail> + 'static {
        let log = log.clone();
        move |message| {
            let _ = gate.recv();
            if message[0] == 99 {
                return Err("broken".into());
            }
            log.lock().unwrap().push(message[0]);
            Ok(())
        }
    }

    fn start(log: &Log) -> (MidiOutput, Told, Receiver<()>, Receiver<Notice>, Sender<()>) {
        let (gate, passes) = mpsc::channel();
        let (notices, told) = mpsc::channel();
        let port = port(log, passes);
        let (out, opened, closed) = start_port(move || Ok(port), None, notices);
        (out, opened, closed, told, gate)
    }

    #[test]
    fn a_hanging_port_holds_nothing_up_and_takes_only_so_much() {
        let (gate, passes) = mpsc::channel::<()>();
        let (entering, entered) = mpsc::channel();
        let (notices, _told) = mpsc::channel();
        // Hangs in the first message until the gate is gone.
        let port = move |_: &[u8]| {
            let _ = entering.send(());
            let _ = passes.recv();
            Ok(())
        };
        let (mut out, _opened, _closed) = start_port(move || Ok(port), None, notices);
        out.send(&cue("1"), vec![vec![1]]).unwrap();
        // The port's thread holds that cue: the queue is empty and stays so
        // (otherwise it could make room between the refusal and the flush).
        entered.recv().unwrap();
        for _ in 0..QUEUED {
            out.send(&cue("2"), vec![vec![2]]).unwrap();
        }
        let refused = out.send(&cue("3"), vec![vec![3]]);
        assert_eq!(refused, Err(Detail::MidiOutputHangs { name: "Desk".into() }));
        let (done, flushed) = mpsc::channel();
        out.flush(done);
        assert!(flushed.recv().is_err(), "no room: answered at once");
        drop(gate);
    }

    #[test]
    fn messages_keep_their_order_and_go_out_before_the_port_closes() {
        let log = Log::default();
        let (mut out, opened, closed, told, gate) = start(&log);
        assert_eq!(opened.recv().unwrap(), PortNews::Open("Desk 1".into()));
        for i in 0..50 {
            out.send(&cue("1"), vec![vec![2 * i], vec![2 * i + 1]]).unwrap();
        }
        // Closed (the program or the show ends, another port is chosen)
        // while everything still waits.
        drop(out);
        drop(gate);
        assert!(closed.recv().is_err(), "disconnected once it is closed");
        assert_eq!(*log.lock().unwrap(), (0..99).collect::<Vec<u8>>(), "99 fails");
        assert_eq!(
            told.recv().unwrap(),
            Notice::CueFailed { cue: cue("1"), item: None, error: "broken".into() }
        );
    }

    #[test]
    fn a_failure_names_its_cue_and_ends_only_its_messages() {
        let log = Log::default();
        let (mut out, _opened, _closed, told, gate) = start(&log);
        drop(gate);
        out.send(&cue("1"), vec![vec![1], vec![99], vec![2]]).unwrap();
        out.send(&cue("2"), vec![vec![3]]).unwrap();
        let (done, flushed) = mpsc::channel();
        out.flush(done);
        assert_eq!(flushed.recv().unwrap(), Ok(()));
        assert_eq!(*log.lock().unwrap(), [1, 3]);
        let told: Vec<Notice> = told.try_iter().collect();
        assert_eq!(told, [Notice::CueFailed { cue: cue("1"), item: None, error: "broken".into() }]);
    }

    #[test]
    fn what_waited_too_long_is_not_sent() {
        let log = Log::default();
        let (mut out, _opened, _closed, told, gate) = start(&log);
        drop(gate);
        let at = Instant::now().checked_sub(TOO_LATE + Duration::from_secs(1)).unwrap();
        out.queue.send(Item::Cue { cue: cue("1"), messages: vec![vec![1]], at }).unwrap();
        out.send(&cue("2"), vec![vec![2]]).unwrap();
        let (done, flushed) = mpsc::channel();
        out.flush(done);
        assert_eq!(flushed.recv().unwrap(), Ok(()));
        assert_eq!(*log.lock().unwrap(), [2]);
        let error = Detail::MidiOutputHangs { name: "Desk".into() };
        assert_eq!(told.recv().unwrap(), Notice::CueFailed { cue: cue("1"), item: None, error });
    }

    #[test]
    fn a_port_is_opened_once_the_one_before_is_closed() {
        let log = Log::default();
        let (mut out, _opened, closed, _told, gate) = start(&log);
        out.send(&cue("1"), vec![vec![1]]).unwrap();
        drop(out);
        let (seen, (notices, _told)) = (log.clone(), mpsc::channel());
        let open = move || {
            let before = seen.lock().unwrap().clone();
            assert_eq!(before, [1], "still open");
            Err::<fn(&[u8]) -> Result<(), Detail>, _>("busy".into())
        };
        let (_next, opened, _) = start_port(open, Some(closed), notices);
        drop(gate);
        assert_eq!(opened.recv().unwrap(), PortNews::Failed("busy".into()));
    }

    #[test]
    fn cues_fail_with_the_reason_the_port_did_not_open() {
        let (notices, told) = mpsc::channel();
        let open = || Err::<fn(&[u8]) -> Result<(), Detail>, _>("busy".into());
        let (mut out, opened, _closed) = start_port(open, None, notices);
        out.send(&cue("1"), vec![vec![1]]).unwrap();
        assert_eq!(opened.recv().unwrap(), PortNews::Failed("busy".into()));
        assert_eq!(
            told.recv().unwrap(),
            Notice::CueFailed { cue: cue("1"), item: None, error: "busy".into() }
        );
    }
}
