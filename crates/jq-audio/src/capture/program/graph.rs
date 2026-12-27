//! What PipeWire's registry shows of the programs that play: their streams, whose they are, the ports to take them at,
//! and where a session manager was told to put them. Fed by `linux.rs`; no call of the system is made here.
//!
//! **Whose a stream is.** PipeWire knows programs as *clients*, and a client says itself what its executable is called
//! (`application.process.binary`). Process numbers are of no use for it: in a sandbox they are others, and all clients of
//! PulseAudio's protocol are connected by the one process that translates it. Those take the name of the program into
//! the properties of their streams, so a stream is asked before its client. Where the executable is one that runs other
//! programs ([`RUNNERS`]), the name the program gives itself counts.
//!
//! The links tell which nodes a stream plays on, and so whether a program is heard past its capture
//! ([`Graph::direct_sound`]).

use std::collections::{BTreeMap, BTreeSet};

use super::direct::{DirectSound, ProgramOutput, Stream, direct_sound};
use super::{OWN_NODES, ProgramInfo, in_order, is_same_program};
use crate::AudioError;

/// Properties of an object, as PipeWire has them.
pub(super) type Props = BTreeMap<String, String>;

/// Executables that stand for the programs they run.
const RUNNERS: [&str; 6] =
    ["pipewire", "pipewire-pulse", "wine", "wine64", "wine-preloader", "wine64-preloader"];

/// The media class of a stream that a program plays.
const PLAYING: &str = "Stream/Output/Audio";

/// Where a stream is to go: a node by its serial or name, or "-1" for the default one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    /// The type of the value, as it was given.
    pub(super) kind: Option<String>,
    pub(super) value: String,
}

/// Two ports to be linked, each with its node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Wire {
    pub(super) from_node: u32,
    pub(super) from_port: u32,
    pub(super) to_node: u32,
    pub(super) to_port: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    In,
    Out,
}

/// This program, as it is among PipeWire's clients.
#[derive(Clone, Debug)]
pub(super) struct Own {
    pub(super) pid: u32,
    /// Its executable's name.
    pub(super) name: String,
}

#[derive(Default)]
struct Node {
    props: Props,
    running: bool,
    /// Muted or at 0.
    silent: bool,
}

struct Port {
    node: u32,
    props: Props,
}

/// See [`Graph::devices`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Devices {
    /// Class, name and description of each.
    nodes: BTreeSet<[String; 3]>,
    default_sink: Option<String>,
    default_source: Option<String>,
}

/// The objects there are, by their ids.
pub(super) struct Graph {
    own: Own,
    clients: BTreeMap<u32, Props>,
    nodes: BTreeMap<u32, Node>,
    ports: BTreeMap<u32, Port>,
    /// The nodes that each link goes from and to.
    links: BTreeMap<u32, (u32, u32)>,
    /// Stream → where it was told to go; `None` while no session manager takes such orders.
    targets: Option<BTreeMap<u32, Target>>,
    /// Counts the session managers that have come.
    managers: u32,
    /// The name of the default output's node.
    default_sink: Option<String>,
    /// The same of the default input's.
    default_source: Option<String>,
    /// The ids of objects that have gone, until they are taken: they may be others' by then.
    gone: BTreeSet<u32>,
}

/// Whether a node of the media class `class` is an output of the system.
pub(super) fn is_sink(class: &str) -> bool {
    matches!(class.strip_suffix("/Virtual").unwrap_or(class), "Audio/Sink" | "Audio/Duplex")
}

fn is_on(props: &Props, key: &str) -> bool {
    props.get(key).is_some_and(|value| value == "true" || value == "1")
}

fn number(props: &Props, key: &str) -> Option<u32> {
    props.get(key)?.parse().ok()
}

fn text<'a>(props: &'a Props, key: &str) -> Option<&'a str> {
    props.get(key).map(|value| value.trim()).filter(|value| !value.is_empty())
}

/// The name in a path of an executable, also of one that has been replaced while it runs.
pub(super) fn file_name(path: &str) -> &str {
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    path.rsplit('/').next().unwrap_or(path)
}

/// What a program calls itself.
fn title(props: &Props) -> Option<&str> {
    let name = text(props, "application.name")?;
    let of_plugin = name.strip_prefix("ALSA plug-in [").and_then(|rest| rest.strip_suffix(']'));
    Some(of_plugin.unwrap_or(name))
}

/// The name of the program these properties are of.
fn program(props: &Props) -> Option<&str> {
    let binary = text(props, "application.process.binary").map(file_name)?;
    if RUNNERS.iter().any(|runner| is_same_program(runner, binary)) { title(props) } else { Some(binary) }
}

impl Graph {
    pub(super) fn new(own: Own) -> Self {
        Self {
            own,
            clients: BTreeMap::new(),
            nodes: BTreeMap::new(),
            ports: BTreeMap::new(),
            links: BTreeMap::new(),
            targets: None,
            managers: 0,
            default_sink: None,
            default_source: None,
            gone: BTreeSet::new(),
        }
    }

    /// A client, or more of its properties.
    pub(super) fn client(&mut self, id: u32, props: Props) {
        self.clients.entry(id).or_default().extend(props);
    }

    /// A node, or more of its properties.
    pub(super) fn node(&mut self, id: u32, props: Props) {
        self.nodes.entry(id).or_default().props.extend(props);
    }

    pub(super) fn node_runs(&mut self, id: u32, running: bool) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.running = running;
        }
    }

    /// Whether a node is muted or at 0.
    pub(super) fn node_silent(&mut self, id: u32, silent: bool) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.silent = silent;
        }
    }

    /// The name of the default output's node, by the session manager.
    pub(super) fn default_sink(&mut self, name: Option<String>) {
        self.default_sink = name;
    }

    /// The name of the default input's node, by the session manager.
    pub(super) fn default_source(&mut self, name: Option<String>) {
        self.default_source = name;
    }

    pub(super) fn port(&mut self, id: u32, props: Props) {
        if let Some(node) = number(&props, "node.id") {
            self.ports.insert(id, Port { node, props });
        }
    }

    pub(super) fn link(&mut self, id: u32, props: &Props) {
        if let Some(ends) = number(props, "link.output.node").zip(number(props, "link.input.node")) {
            self.links.insert(id, ends);
        }
    }

    /// A session manager has come, which will tell the targets it knows, or has gone, and they with it.
    pub(super) fn manager(&mut self, there: bool) {
        self.targets = there.then(BTreeMap::new);
        self.default_sink = None;
        self.default_source = None;
        self.managers += u32::from(there);
    }

    /// An entry of the session manager's metadata, `None` for one that was removed; without a key all of the subject.
    pub(super) fn metadata(
        &mut self,
        subject: u32,
        key: Option<&str>,
        kind: Option<&str>,
        value: Option<&str>,
    ) {
        let Some(targets) = &mut self.targets else { return };
        match (key, value) {
            (Some("target.object"), Some(value)) => {
                let target = Target { kind: kind.map(str::to_owned), value: value.to_owned() };
                targets.insert(subject, target);
            }
            (Some("target.object") | None, _) => {
                targets.remove(&subject);
            }
            _ => {}
        }
    }

    pub(super) fn removed(&mut self, id: u32) {
        self.gone.insert(id);
        self.clients.remove(&id);
        self.nodes.remove(&id);
        self.ports.remove(&id);
        self.links.remove(&id);
        if let Some(targets) = &mut self.targets {
            targets.remove(&id);
        }
    }

    /// The ids of what has gone since the last call.
    pub(super) fn take_gone(&mut self) -> BTreeSet<u32> {
        std::mem::take(&mut self.gone)
    }

    fn client_of(&self, node: &Node) -> Option<&Props> {
        self.clients.get(&number(&node.props, "client.id")?)
    }

    /// The program a node is of.
    fn program_of<'a>(&'a self, node: &'a Node) -> Option<&'a str> {
        let client = self.client_of(node);
        program(&node.props)
            .or_else(|| program(client?))
            .or_else(|| title(&node.props))
            .or_else(|| title(client?))
    }

    fn is_own(&self, node: &Node) -> bool {
        self.client_of(node).and_then(|client| number(client, "pipewire.sec.pid")) == Some(self.own.pid)
            || self.program_of(node).is_some_and(|name| is_same_program(name, &self.own.name))
    }

    /// What programs play, but this one, each with the name of its program.
    fn playing(&self) -> impl Iterator<Item = (u32, &Node, &str)> {
        self.nodes
            .iter()
            .filter(|(_, node)| text(&node.props, "media.class") == Some(PLAYING) && !self.is_own(node))
            .filter_map(|(&id, node)| Some((id, node, self.program_of(node)?)))
    }

    /// The streams the program `name` plays.
    pub(super) fn streams_of(&self, name: &str) -> BTreeSet<u32> {
        self.playing().filter(|(_, _, of)| is_same_program(of, name)).map(|(id, ..)| id).collect()
    }

    /// Where the program `name` is heard past its capture: on the outputs its streams are linked to. The nodes that
    /// programs are taken over with are none.
    pub(super) fn direct_sound(&self, name: &str) -> DirectSound {
        let mut streams = Vec::new();
        for id in self.streams_of(name) {
            let Some(node) = self.nodes.get(&id) else { continue };
            let sinks: BTreeSet<u32> = (self.links.values())
                .filter(|&&(from, to)| from == id && self.output(to).is_some())
                .map(|&(_, to)| to)
                .collect();
            let stream = |output| Stream { playing: node.running, silent: node.silent, output };
            if sinks.is_empty() {
                streams.push(stream(None));
            }
            streams.extend(sinks.into_iter().map(|sink| stream(Some(sink))));
        }
        direct_sound(&streams, |sink| self.output(sink))
    }

    /// The output of the system a node is, if it is one, and whether it is muted or at 0.
    fn output(&self, id: u32) -> Option<(ProgramOutput, bool)> {
        let node =
            self.nodes.get(&id).filter(|node| text(&node.props, "media.class").is_some_and(is_sink))?;
        let name = text(&node.props, "node.name").filter(|name| !name.starts_with(OWN_NODES))?;
        let output = ProgramOutput {
            name: text(&node.props, "node.description").unwrap_or(name).to_owned(),
            // As cpal names it, with its host.
            id: format!("pipewire:{name}"),
            is_default: self.default_sink.as_deref() == Some(name),
        };
        Some((output, node.silent))
    }

    /// What the program `name` calls itself, if it runs: it plays something, is a client, or is among `processes`, the
    /// names of the executables that run.
    pub(super) fn find(
        &self,
        name: &str,
        processes: impl FnOnce() -> BTreeSet<String>,
    ) -> Result<Option<String>, AudioError> {
        if is_same_program(name, &self.own.name) {
            return Err(AudioError::ProgramOwn);
        }
        let of_stream = self.playing().find(|(_, _, of)| is_same_program(of, name));
        if let Some((_, node, of)) = of_stream {
            return Ok(Some(self.title_of(node).unwrap_or(of).to_owned()));
        }
        let of_client =
            self.clients.values().find(|c| program(c).is_some_and(|of| is_same_program(of, name)));
        if let Some(client) = of_client {
            return Ok(Some(title(client).unwrap_or(name).to_owned()));
        }
        Ok(processes().into_iter().find(|process| is_same_program(process, name)))
    }

    fn title_of<'a>(&'a self, node: &'a Node) -> Option<&'a str> {
        title(&node.props).or_else(|| title(self.client_of(node)?))
    }

    /// What the lists of the system's devices show, to tell whether they have changed.
    pub(super) fn devices(&self) -> Devices {
        let of = |node: &Node, key| text(&node.props, key).unwrap_or_default().to_owned();
        let nodes = (self.nodes.values())
            .map(|node| ["media.class", "node.name", "node.description"].map(|key| of(node, key)))
            .filter(|[class, name, _]| class.starts_with("Audio/") && !name.starts_with(OWN_NODES))
            .collect();
        Devices {
            nodes,
            default_sink: self.default_sink.clone(),
            default_source: self.default_source.clone(),
        }
    }

    /// The programs that have a stream open, each once, those that play first.
    pub(super) fn programs(&self) -> Vec<ProgramInfo> {
        let mut programs = BTreeMap::<String, ProgramInfo>::new();
        for (_, node, name) in self.playing() {
            let entry = programs.entry(name.to_lowercase()).or_insert_with(|| ProgramInfo {
                name: name.to_owned(),
                title: self.title_of(node).unwrap_or(name).to_owned(),
                playing: false,
            });
            entry.playing |= node.running;
        }
        in_order(programs.into_values().collect())
    }

    /// The ports of a node for the left and the right side: front left and right where it has them, whatever other
    /// channels there are; else, as with the channels of an interface, which have no place, the first two; a single
    /// one is both. `None` while there are none, or only one of a pair so far.
    fn sides(&self, node: u32, direction: Direction) -> Option<[u32; 2]> {
        let wanted = if direction == Direction::In { "in" } else { "out" };
        let mut ports: Vec<(u32, u32, Option<&str>)> = self
            .ports
            .iter()
            .filter(|(_, port)| port.node == node && text(&port.props, "port.direction") == Some(wanted))
            .filter(|(_, port)| !is_on(&port.props, "port.monitor") && !is_on(&port.props, "port.control"))
            .map(|(&id, port)| {
                (number(&port.props, "port.id").unwrap_or(id), id, text(&port.props, "audio.channel"))
            })
            .collect();
        ports.sort_unstable();
        let of = |channel| ports.iter().find(|port| port.2 == Some(channel)).map(|port| port.1);
        match (of("FL"), of("FR"), &ports[..]) {
            (Some(left), Some(right), _) => Some([left, right]),
            (None, None, [one]) => Some([one.1; 2]),
            (None, None, [left, right, ..]) => Some([left.1, right.1]),
            _ => None,
        }
    }

    /// What links a node to another one, left to left and right to right; nothing until both have their ports.
    pub(super) fn wires(&self, from: u32, to: u32) -> Vec<Wire> {
        let sides = self.sides(from, Direction::Out).zip(self.sides(to, Direction::In));
        let Some((from_ports, to_ports)) = sides else { return Vec::new() };
        let wire = |(from_port, to_port)| Wire { from_node: from, from_port, to_node: to, to_port };
        from_ports.into_iter().zip(to_ports).map(wire).collect()
    }

    /// Whether sound can be taken in at a node yet.
    pub(super) fn is_ready(&self, node: u32) -> bool {
        self.sides(node, Direction::In).is_some()
    }

    pub(super) fn are_linked(&self, from: u32, to: u32) -> bool {
        self.links.values().any(|&ends| ends == (from, to))
    }

    /// Whether this program plays into the node `ours`, so that a cue of what comes in there would feed itself back. While
    /// it is a sink, a session manager makes it the default output when there is no other left, and anybody may
    /// choose it in the system's mixer.
    pub(super) fn is_fed_back(&self, ours: u32) -> bool {
        let is_own = |from| self.nodes.get(&from).is_some_and(|node| self.is_own(node));
        self.links.values().any(|&(from, to)| to == ours && is_own(from))
    }

    /// Whether the session manager moves a stream when it is told to. Not one that is to stay where it is, or that would
    /// be ended if the node it was moved to went away.
    pub(super) fn can_be_moved(&self, stream: u32) -> bool {
        const FIXED: [&str; 3] = ["node.dont-move", "node.dont-reconnect", "node.dont-fallback"];
        self.targets.is_some()
            && self.nodes.get(&stream).is_some_and(|node| !FIXED.iter().any(|key| is_on(&node.props, key)))
    }

    /// How often a session manager has come; with another one all targets are forgotten.
    pub(super) fn managers(&self) -> u32 {
        self.managers
    }

    /// Where a stream was told to go.
    pub(super) fn target(&self, stream: u32) -> Option<&Target> {
        self.targets.as_ref()?.get(&stream)
    }

    /// The target that means a node, once it can be named by its serial (an id may become another node's).
    pub(super) fn target_to(&self, node: u32) -> Option<Target> {
        let serial = text(&self.nodes.get(&node)?.props, "object.serial")?;
        Some(Target { kind: Some("Spa:Id".into()), value: serial.to_owned() })
    }

    /// The name of the node that a target means by its serial, if there is such a node.
    fn node_with(&self, serial: &str) -> Option<&str> {
        let node =
            self.nodes.values().find(|node| text(&node.props, "object.serial") == Some(serial.trim()))?;
        Some(text(&node.props, "node.name").unwrap_or_default())
    }

    /// Whether a target is a node made to take a program over ([`OWN_NODES`]), also by another copy of this program.
    pub(super) fn is_taken_over(&self, target: &Target) -> bool {
        target.value.starts_with(OWN_NODES)
            || self.node_with(&target.value).is_some_and(|name| name.starts_with(OWN_NODES))
    }

    /// Whether a target means a node that has gone for good: serials are never given out again. A name may come back.
    pub(super) fn is_gone(&self, target: &Target) -> bool {
        target.value.trim().parse::<u64>().is_ok() && self.node_with(&target.value).is_none()
    }
}

#[cfg(test)]
pub(super) mod tests;
