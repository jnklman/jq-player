//! The calls to PipeWire: reads its registry into a [`Graph`], captures with a stream of ours, and carries out what the
//! [`Tap`] decides.
//!
//! A capture has a thread with a loop and a connection of its own, so what it makes in PipeWire (its node, its links)
//! goes with it, also if this program is killed. The callbacks of the loop only take notes; everything else is done
//! between its turns, where nothing of PipeWire is in the middle of something. None of them may panic: they are called
//! from C, which would end the program.
//!
//! The node is a stream that takes in stereo at the engine's rate; PipeWire resamples and sums what is linked to it. As
//! a sink, for taking over, it is the same but for its class. It asks for no buffer size: that is one for all that
//! plays on a device, so it would change the output's. It is always processed, so silence comes in when nothing plays,
//! and the supervisor can tell a silent program from a capture that has died.
//!
//! The same connection follows the mute and the volumes of streams and outputs, which with the links tell where else the
//! program is heard ([`Graph::direct_sound`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::client::{Client, ClientListener};
use pw::context::ContextRc;
use pw::core::{CoreRc, PW_ID_CORE};
use pw::link::Link;
use pw::loop_::Timeout;
use pw::main_loop::MainLoopRc;
use pw::metadata::{Metadata, MetadataListener};
use pw::node::{Node, NodeListener, NodeState};
use pw::properties::PropertiesBox;
use pw::registry::{GlobalObject, RegistryRc};
use pw::spa::buffer::Data;
use pw::spa::param::ParamType;
use pw::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pw::spa::pod::serialize::PodSerializer;
use pw::spa::pod::{Object, Pod, Value};
use pw::spa::utils::Id;
use pw::spa::utils::dict::DictRef;
use pw::spa::utils::{Direction, SpaTypes};
use pw::stream::{StreamFlags, StreamListener, StreamRc, StreamState};
use pw::types::ObjectType;

use super::direct::{DirectSound, Found};
use super::graph::{Devices, Graph, Own, Props, Wire, file_name, is_sink};
use super::tap::{Step, Tap};
use super::{OWN_NODES, ProgramInfo};
use crate::capture::feed::InputPulse;
use crate::capture::{CaptureInfo, Feed, Opened, Source, Wiring};
use crate::pipewire_default::{Init, node_name};
use crate::watch::failure_code;
use crate::{AudioError, lock};

const CHANNELS: u16 = 2;
/// Gives up when the server does not answer in time.
const TIMEOUT: Duration = Duration::from_millis(500);
/// Longest that closing waits until the streams are back where they were.
const UNDO_TIMEOUT: Duration = Duration::from_millis(200);
/// Longest that the end of the program waits for all captures.
const RELEASE_TIMEOUT: Duration = Duration::from_millis(400);
/// Longest without a look at the graph.
const TURN: Duration = Duration::from_millis(250);
/// How often a program without a stream is looked for.
const LOOK: Duration = Duration::from_secs(1);
/// A volume (linear) from which on down nothing is heard, -80 dB.
const INAUDIBLE: f32 = 0.000_1;
/// What is passed on instead of what comes in while this program plays into its own node.
static SILENCE: [f32; 16_384] = [0.0; 16_384];
/// Longest that opening takes, all included.
const START: Duration = Duration::from_secs(3);

/// The captures whose threads run, to end them with the program.
static OPEN: Mutex<Running> = Mutex::new(Running { ends: BTreeMap::new(), count: 0, over: false });
/// One of them has ended.
static ENDED: Condvar = Condvar::new();

struct Running {
    /// What ends each capture.
    ends: BTreeMap<u64, pw::channel::Sender<()>>,
    /// How many there have been.
    count: u64,
    /// The program ends, so none is opened any more.
    over: bool,
}

fn running() -> MutexGuard<'static, Running> {
    lock(&OPEN)
}

/// An entry in [`OPEN`], for as long as a capture's thread runs.
struct Entry(u64);

impl Entry {
    /// `None` once the program ends.
    fn new(end: pw::channel::Sender<()>) -> Option<Self> {
        let mut running = running();
        if running.over {
            return None;
        }
        running.count += 1;
        let id = running.count;
        running.ends.insert(id, end);
        Some(Self(id))
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        running().ends.remove(&self.0);
        ENDED.notify_all();
    }
}

/// See [`super::release_programs`].
pub(super) fn release() {
    let mut running = running();
    running.over = true;
    for end in running.ends.values() {
        let _ = end.send(());
    }
    drop(ENDED.wait_timeout_while(running, RELEASE_TIMEOUT, |running| !running.ends.is_empty()));
}

/// What the callbacks have noted.
struct Notes {
    graph: Graph,
    /// To be let go of, but not in a callback.
    gone: Vec<Bound>,
    gone_manager: Option<Manager>,
    bound: BTreeMap<u32, Bound>,
    manager: Option<Manager>,
    /// The last answer to [`pw::core::Core::sync`].
    answered: Option<i32>,
    /// The server has gone.
    lost: bool,
}

/// An object whose properties are followed. The listener goes first, as it is in a list of the object.
enum Bound {
    Client { _listener: ClientListener, _client: Client },
    Node { _listener: NodeListener, _node: Node },
}

/// The session manager's metadata.
struct Manager {
    id: u32,
    _listener: MetadataListener,
    metadata: Metadata,
}

impl Notes {
    /// An object has gone. At once, as another one may come with its id before the loop has turned.
    fn removed(&mut self, id: u32) {
        self.graph.removed(id);
        self.gone.extend(self.bound.remove(&id));
        if self.manager.as_ref().is_some_and(|manager| manager.id == id) {
            self.gone_manager = self.manager.take();
            self.graph.manager(false);
        }
    }
}

/// Lets a callback write to the notes, if they are still there.
fn note(notes: &Weak<RefCell<Notes>>, write: impl FnOnce(&mut Notes)) {
    if let Some(notes) = notes.upgrade()
        && let Ok(mut notes) = notes.try_borrow_mut()
    {
        write(&mut notes);
    }
}

fn props_of(dict: Option<&DictRef>) -> Props {
    dict.into_iter().flat_map(DictRef::iter).map(|(key, value)| (key.to_owned(), value.to_owned())).collect()
}

/// A connection to PipeWire that follows its registry. The fields are let go of in this order.
struct Connection {
    _registry_listener: pw::registry::Listener,
    _core_listener: pw::core::Listener,
    notes: Rc<RefCell<Notes>>,
    core: CoreRc,
    main_loop: MainLoopRc,
    _init: Init,
}

impl Connection {
    /// `None` without a server.
    fn open() -> Option<Self> {
        let init = Init::new();
        let main_loop = MainLoopRc::new(None).ok()?;
        let context = ContextRc::new(&main_loop, None).ok()?;
        let core = context.connect_rc(None).ok()?;
        let registry = core.get_registry_rc().ok()?;
        let name = std::fs::read_link("/proc/self/exe").unwrap_or_default();
        let own = Own { pid: std::process::id(), name: file_name(&name.to_string_lossy()).to_owned() };
        let notes = Rc::new(RefCell::new(Notes {
            graph: Graph::new(own),
            gone: Vec::new(),
            gone_manager: None,
            bound: BTreeMap::new(),
            manager: None,
            answered: None,
            lost: false,
        }));
        let core_listener = core
            .add_listener_local()
            .done({
                let notes = Rc::downgrade(&notes);
                move |id, answer| {
                    if id == PW_ID_CORE {
                        note(&notes, |notes| notes.answered = Some(answer.raw()));
                    }
                }
            })
            .error({
                let notes = Rc::downgrade(&notes);
                move |id, _, code, _| {
                    // (Others are of single objects, such as a link to a port that has just gone.)
                    const BROKEN_PIPE: i32 = 32;
                    if id == PW_ID_CORE && code == -BROKEN_PIPE {
                        note(&notes, |notes| notes.lost = true);
                    }
                }
            })
            .register();
        let registry_listener = registry
            .add_listener_local()
            .global({
                // (Held by the listener, which goes before it.)
                let (registry, notes) = (registry.clone(), Rc::downgrade(&notes));
                move |global| found(&registry, &notes, global)
            })
            .global_remove({
                let notes = Rc::downgrade(&notes);
                move |id| {
                    note(&notes, |notes| notes.removed(id));
                }
            })
            .register();
        Some(Self {
            _registry_listener: registry_listener,
            _core_listener: core_listener,
            notes,
            core,
            main_loop,
            _init: init,
        })
    }

    /// Lets the callbacks run for up to `wait`, or until something has come.
    fn turn(&self, wait: Duration) {
        const INTERRUPTED: i32 = 4;
        let result = self.main_loop.loop_().iterate(Timeout::Finite(wait));
        let mut notes = self.notes.borrow_mut();
        notes.lost |= result < 0 && result != -INTERRUPTED;
        notes.gone.clear();
        notes.gone_manager = None;
    }

    /// Waits until the server has done all it was told so far, and its answers are here; whether it has.
    fn round_trip(&self, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        let Ok(asked) = self.core.sync(0) else { return false };
        loop {
            {
                let notes = self.notes.borrow();
                if notes.lost || notes.answered == Some(asked.raw()) {
                    return !notes.lost;
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // (In whole milliseconds, of which there is to be one at least.)
            self.turn(left.max(Duration::from_millis(1)));
        }
    }

    /// Waits for the graph as it is: the first round brings the objects, the second what was asked of them.
    fn read_graph(&self) -> bool {
        self.round_trip(TIMEOUT) && self.round_trip(TIMEOUT)
    }
}

/// An object has come up in the registry.
fn found(registry: &RegistryRc, notes: &Weak<RefCell<Notes>>, global: &GlobalObject<&DictRef>) {
    let (id, props) = (global.id, props_of(global.props));
    match global.type_ {
        ObjectType::Client => {
            note(notes, |notes| notes.graph.client(id, props));
            // The registry does not tell the executable.
            let Ok(client) = registry.bind::<Client, _>(global) else { return };
            let listener = client
                .add_listener_local()
                .info({
                    let notes = notes.clone();
                    move |info| note(&notes, |notes| notes.graph.client(id, props_of(info.props())))
                })
                .register();
            let bound = Bound::Client { _listener: listener, _client: client };
            note(notes, |notes| drop(notes.bound.insert(id, bound)));
        }
        ObjectType::Node => {
            let class = props.get("media.class").map_or("", String::as_str);
            let is_followed = class.starts_with("Stream/Output") || is_sink(class);
            note(notes, |notes| notes.graph.node(id, props));
            if !is_followed {
                return;
            }
            let Ok(node) = registry.bind::<Node, _>(global) else { return };
            let listener = node
                .add_listener_local()
                .info({
                    let notes = notes.clone();
                    move |info| {
                        let runs = matches!(info.state(), NodeState::Running);
                        note(&notes, |notes| {
                            notes.graph.node(id, props_of(info.props()));
                            notes.graph.node_runs(id, runs);
                        });
                    }
                })
                .param({
                    let notes = notes.clone();
                    move |_, kind, _, _, param| {
                        if kind == ParamType::Props
                            && let Some(silent) = param.and_then(is_silent)
                        {
                            note(&notes, |notes| notes.graph.node_silent(id, silent));
                        }
                    }
                })
                .register();
            // (They come now, and again with each change.)
            node.subscribe_params(&[ParamType::Props]);
            let bound = Bound::Node { _listener: listener, _node: node };
            note(notes, |notes| drop(notes.bound.insert(id, bound)));
        }
        ObjectType::Port => note(notes, |notes| notes.graph.port(id, props)),
        ObjectType::Link => note(notes, |notes| notes.graph.link(id, &props)),
        ObjectType::Metadata if props.get("metadata.name").is_some_and(|name| name == "default") => {
            let Ok(metadata) = registry.bind::<Metadata, _>(global) else { return };
            let listener = metadata
                .add_listener_local()
                .property({
                    let notes = notes.clone();
                    move |subject, key, kind, value| {
                        note(&notes, |notes| match key {
                            Some("default.audio.sink") => {
                                notes.graph.default_sink(value.and_then(node_name));
                            }
                            Some("default.audio.source") => {
                                notes.graph.default_source(value.and_then(node_name));
                            }
                            key => notes.graph.metadata(subject, key, kind, value),
                        });
                        0
                    }
                })
                .register();
            note(notes, |notes| {
                notes.graph.manager(true);
                notes.manager = Some(Manager { id, _listener: listener, metadata });
            });
        }
        _ => {}
    }
}

/// Whether a node with these properties (its param "Props") is muted or at 0; `None` if they do not tell. It is called in
/// a callback, so it takes nothing for granted.
fn is_silent(props: &Pod) -> Option<bool> {
    let props = props.as_object().ok()?;
    let value = |key| props.find_prop(Id(key)).map(|prop| prop.value());
    let mute = value(pw::spa::sys::SPA_PROP_mute).and_then(|mute| mute.get_bool().ok());
    let volumes = value(pw::spa::sys::SPA_PROP_channelVolumes)
        .filter(|volumes| volumes.is_array())
        .map(|volumes| floats(volumes.as_bytes()))
        .filter(|volumes| !volumes.is_empty());
    if mute.is_none() && volumes.is_none() {
        return None;
    }
    let at_zero = volumes.is_some_and(|volumes| volumes.iter().all(|&volume| volume <= INAUDIBLE));
    Some(mute == Some(true) || at_zero)
}

/// The numbers of an array of them, with its header; none of another type. In front of them are the size and the type of
/// the array, and of what it holds.
fn floats(array: &[u8]) -> Vec<f32> {
    let words: Vec<[u8; 4]> = array.as_chunks::<4>().0.to_vec();
    match &words[..] {
        [_, _, size, of, values @ ..]
            if u32::from_ne_bytes(*size) == 4 && u32::from_ne_bytes(*of) == pw::spa::sys::SPA_TYPE_Float =>
        {
            values.iter().map(|&value| f32::from_ne_bytes(value)).collect()
        }
        _ => Vec::new(),
    }
}

/// The names of the executables that run, as far as this user may know.
fn processes() -> BTreeSet<String> {
    let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|entry| std::fs::read_link(entry.path().join("exe")).ok())
        .map(|path| file_name(&path.to_string_lossy()).to_owned())
        .collect()
}

/// See [`super::list_programs`].
pub(super) fn list() -> Result<Option<Vec<ProgramInfo>>, AudioError> {
    let Some(connection) = Connection::open() else { return Ok(None) };
    // What has come in time.
    connection.read_graph();
    let programs = connection.notes.borrow().graph.programs();
    Ok(Some(programs))
}

/// See [`super::follow_graph`].
pub(super) fn follow(mut tell: impl FnMut(Devices, Vec<ProgramInfo>) -> bool) {
    let Some(connection) = Connection::open() else { return };
    // (Until all is there, it would look as if devices came one by one.)
    if !connection.read_graph() {
        return;
    }
    loop {
        let (devices, programs) = {
            let mut notes = connection.notes.borrow_mut();
            if notes.lost {
                return;
            }
            // Nobody asks for these here, and they would pile up.
            notes.graph.take_gone();
            (notes.graph.devices(), notes.graph.programs())
        };
        if !tell(devices, programs) {
            return;
        }
        connection.turn(TURN);
    }
}

/// The samples of a buffer. For the audio thread.
fn samples(data: &Data) -> &[f32] {
    let raw = data.as_raw();
    if raw.data.is_null() || raw.chunk.is_null() {
        return &[];
    }
    // SAFETY: `data` borrows the buffer, which is ours until it is queued again. It has `maxsize` bytes, and no more are
    // taken, whatever the chunk says. Any bits make a number.
    unsafe {
        let chunk = &*raw.chunk;
        let offset = chunk.offset.min(raw.maxsize);
        let size = chunk.size.min(raw.maxsize - offset);
        let bytes = std::slice::from_raw_parts(raw.data.cast::<u8>().add(offset as usize), size as usize);
        match bytes.align_to::<f32>() {
            ([], samples, _) => samples,
            _ => &[],
        }
    }
}

/// What the audio thread has.
struct Intake {
    feed: Feed,
    fed_back: Arc<AtomicBool>,
}

impl Intake {
    /// Takes a buffer. For the audio thread.
    fn take(&mut self, samples: &[f32]) {
        let channels = usize::from(CHANNELS);
        if self.fed_back.load(Ordering::Relaxed) {
            // (As much as came in, or the capture would count as stalled.)
            samples.chunks(SILENCE.len()).for_each(|part| self.feed.push(&SILENCE[..part.len()], channels));
        } else {
            self.feed.push(samples, channels);
        }
    }
}

/// The stream that captures.
struct Capturing {
    listeners: Option<(StreamListener<Intake>, StreamListener<()>)>,
    stream: StreamRc,
    /// This program plays into it ([`Graph::is_fed_back`]), so silence is passed on.
    fed_back: Arc<AtomicBool>,
}

impl Capturing {
    /// `title`: what the program calls itself.
    fn start(
        core: &CoreRc,
        title: &str,
        take_over: bool,
        sample_rate: u32,
        feed: Feed,
    ) -> Result<Self, pw::Error> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let label = format!("jQ Player: {}", title.replace('\0', ""));
        let mut props = PropertiesBox::new();
        // Never the same name twice: session managers remember a program's target by its name.
        props.insert("node.name", format!("{OWN_NODES}{}-{count}", std::process::id()));
        props.insert("node.description", label.clone());
        props.insert("media.name", label.clone());
        props.insert("media.type", "Audio");
        props.insert("media.category", "Capture");
        props.insert("media.class", if take_over { "Audio/Sink" } else { "Stream/Input/Audio" });
        props.insert("application.name", "jQ Player");
        props.insert("audio.position", "FL,FR");
        // Processed by a driver of its own where it is linked to nothing that has one.
        props.insert("node.always-process", "true");
        props.insert("node.want-driver", "true");
        props.insert("node.pause-on-idle", "false");
        props.insert("session.suspend-timeout-seconds", "0");
        // Linked by the tap alone.
        props.insert("node.autoconnect", "false");
        // Always at full level, and never the default output of its own accord.
        props.insert("state.restore-props", "false");
        props.insert("state.restore-target", "false");
        props.insert("node.virtual", "true");
        props.insert("priority.session", "0");

        let stream = StreamRc::new(core.clone(), &label, props)?;
        // Apart, as the audio thread calls the first one and the loop the second one: each has what it needs for itself.
        let pulse = feed.pulse();
        let fed_back = Arc::new(AtomicBool::new(false));
        let audio = stream
            .add_local_listener_with_user_data(Intake { feed, fed_back: fed_back.clone() })
            .process(|stream, intake| {
                while let Some(mut buffer) = stream.dequeue_buffer() {
                    if let Some(data) = buffer.datas_mut().first() {
                        intake.take(samples(data));
                    }
                }
            })
            .register()?;
        let state = stream
            .add_local_listener::<()>()
            .state_changed(move |_, (), _, state| {
                if matches!(state, StreamState::Error(_)) {
                    fail(&pulse, cpal::ErrorKind::StreamInvalidated);
                }
            })
            .register()?;
        let capturing = Self { listeners: Some((audio, state)), stream, fed_back };

        let mut format = AudioInfoRaw::new();
        format.set_format(AudioFormat::F32LE);
        format.set_rate(sample_rate);
        format.set_channels(u32::from(CHANNELS));
        let mut position = format.position();
        position[0] = pw::spa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = pw::spa::sys::SPA_AUDIO_CHANNEL_FR;
        format.set_position(position);
        let format = Value::Object(Object {
            type_: SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: format.into(),
        });
        let format = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &format)
            .map(|(cursor, _)| cursor.into_inner())
            .map_err(|_| pw::Error::CreationFailed)?;
        let format = Pod::from_bytes(&format).ok_or(pw::Error::CreationFailed)?;
        let flags = StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
        capturing.stream.connect(Direction::Input, None, flags, &mut [format])?;
        Ok(capturing)
    }

    /// The node's id, once it has one.
    fn node(&self) -> Option<u32> {
        Some(self.stream.node_id()).filter(|&id| id != pw::constants::ID_ANY)
    }
}

impl Drop for Capturing {
    fn drop(&mut self) {
        // The audio thread has let go of the feed once this is done.
        let _ = self.stream.disconnect();
        self.listeners.take();
    }
}

fn fail(pulse: &InputPulse, kind: cpal::ErrorKind) {
    pulse.pulse.failure.store(failure_code(kind), Ordering::Relaxed);
}

/// What there is to do for the thread of a capture.
struct Order {
    name: String,
    take_over: bool,
    sample_rate: u32,
    feed: Feed,
    /// Whether the program still runs.
    runs: Arc<AtomicBool>,
    /// Where else it is heard.
    found: Found,
}

/// Captures until told to end, that is until something comes over `end`. What the program calls itself goes to
/// `answer` as soon as it is captured, or why it is not.
fn run(order: Order, end: pw::channel::Receiver<()>, answer: &Sender<Result<String, AudioError>>) {
    let Order { name, take_over, sample_rate, feed, runs, found } = order;
    let pulse = feed.pulse();
    let begin = || {
        let connection = Connection::open().ok_or(AudioError::NoProgramCapture)?;
        if !connection.read_graph() {
            return Err(AudioError::Stopped);
        }
        let title = connection.notes.borrow().graph.find(&name, processes)?;
        let title = title.ok_or_else(|| AudioError::ProgramNotRunning(name.clone()))?;
        let capturing = Capturing::start(&connection.core, &title, take_over, sample_rate, feed)
            .map_err(|e| AudioError::ProgramCapture(e.to_string()))?;
        Ok((connection, capturing, title))
    };
    let (connection, capturing) = match begin() {
        Ok((connection, capturing, title)) => {
            let _ = answer.send(Ok(title));
            (connection, capturing)
        }
        Err(e) => {
            let _ = answer.send(Err(e));
            return;
        }
    };
    let ended = Rc::new(Cell::new(false));
    let _end = end.attach(connection.main_loop.loop_(), {
        let ended = ended.clone();
        move |()| ended.set(true)
    });
    let mut wires = BTreeMap::new();
    let mut tap = Tap::new(name.clone(), take_over);
    let mut looked = Instant::now();
    while !ended.get() {
        let now = Instant::now();
        if let Some(ours) = capturing.node() {
            let is_fed_back = connection.notes.borrow().graph.is_fed_back(ours);
            capturing.fed_back.store(is_fed_back, Ordering::Relaxed);
            let mut steps = tap.forget(&connection.notes.borrow_mut().graph.take_gone());
            steps.extend(tap.steps(&connection.notes.borrow().graph, ours, now));
            carry_out(steps, &connection, &mut wires);
        }
        if now.saturating_duration_since(looked) >= LOOK {
            looked = now;
            let program = connection.notes.borrow().graph.find(&name, processes);
            runs.store(!matches!(program, Ok(None)), Ordering::Relaxed);
            found.set(connection.notes.borrow().graph.direct_sound(&name));
        }
        connection.turn(TURN);
        if connection.notes.borrow().lost {
            fail(&pulse, cpal::ErrorKind::HostUnavailable);
            return;
        }
    }
    let steps = tap.undo(&connection.notes.borrow().graph);
    if !steps.is_empty() {
        carry_out(steps, &connection, &mut wires);
        // Before the sink goes.
        connection.round_trip(UNDO_TIMEOUT);
    }
}

fn carry_out(steps: Vec<Step>, connection: &Connection, wires: &mut BTreeMap<Wire, Link>) {
    for step in steps {
        match step {
            Step::Link(wire) => {
                let mut props = PropertiesBox::new();
                props.insert("link.output.node", wire.from_node.to_string());
                props.insert("link.output.port", wire.from_port.to_string());
                props.insert("link.input.node", wire.to_node.to_string());
                props.insert("link.input.port", wire.to_port.to_string());
                if let Ok(link) = connection.core.create_object::<Link>("link-factory", &props) {
                    wires.insert(wire, link);
                }
            }
            // (The server takes it away with the proxy.)
            Step::Unlink(wire) => drop(wires.remove(&wire)),
            Step::Move { stream, to } => {
                if let Some(manager) = &connection.notes.borrow().manager {
                    let kind = to.as_ref().and_then(|to| to.kind.as_deref());
                    let value = to.as_ref().map(|to| to.value.as_str());
                    manager.metadata.set_property(stream, "target.object", kind, value);
                }
            }
        }
    }
}

/// A program as a source of a capture.
pub(super) struct PipeWireSource {
    name: String,
    take_over: bool,
    sample_rate: u32,
    /// Whether the program still runs, by the capture that is open.
    runs: Arc<AtomicBool>,
    /// Where else it is heard, by the same.
    found: Found,
}

impl PipeWireSource {
    pub(super) fn new(name: String, take_over: bool, sample_rate: u32) -> Self {
        Self { name, take_over, sample_rate, runs: Arc::default(), found: Found::default() }
    }
}

/// A running capture. Dropping it puts back what it has changed and waits for that.
pub(super) struct Thread {
    end: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Thread {
    fn drop(&mut self) {
        let _ = self.end.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Source for PipeWireSource {
    type Stream = Thread;

    fn open(&mut self, _channels: u16, wiring: &mut Wiring) -> Result<Opened<Thread>, AudioError> {
        self.runs = Arc::new(AtomicBool::new(true));
        self.found = Found::default();
        let order = Order {
            name: self.name.clone(),
            take_over: self.take_over,
            sample_rate: self.sample_rate,
            feed: wiring.feed(),
            runs: self.runs.clone(),
            found: self.found.clone(),
        };
        let (end, ends) = pw::channel::channel();
        let (answer, answered) = mpsc::channel();
        let entry = Entry::new(end.clone()).ok_or(AudioError::Stopped)?;
        let thread = std::thread::Builder::new()
            .name("jq-audio-pipewire".into())
            .spawn(move || {
                run(order, ends, &answer);
                drop(entry);
            })
            .map_err(|_| AudioError::Stopped)?;
        let Ok(answer) = answered.recv_timeout(START) else {
            // It hangs, so it is not waited for.
            let _ = end.send(());
            return Err(AudioError::Stopped);
        };
        let title = answer?;
        Ok(Opened {
            stream: Thread { end, thread: Some(thread) },
            info: CaptureInfo {
                host: "PipeWire".into(),
                device: title,
                device_detail: self.name.clone(),
                sample_rate: self.sample_rate,
                channels: CHANNELS,
                packet: 0,
            },
            max_channels: CHANNELS,
        })
    }

    /// Once the program has ended, it is looked for again.
    fn moved(&mut self) -> bool {
        !self.runs.load(Ordering::Relaxed)
    }

    fn direct_sound(&self) -> DirectSound {
        self.found.get()
    }
}
