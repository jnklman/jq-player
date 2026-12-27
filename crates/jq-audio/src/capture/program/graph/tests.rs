use super::*;

/// This program's process.
const OWN: u32 = 77;

pub fn props(props: &[(&str, &str)]) -> Props {
    props.iter().map(|&(key, value)| (key.to_owned(), value.to_owned())).collect()
}

/// A graph with a session manager, the output "speakers" (30), and this program's client (1), which plays on it (2).
pub fn graph() -> Graph {
    let mut graph = Graph::new(Own { pid: OWN, name: "cue".into() });
    graph.manager(true);
    graph.client(1, props(&[("pipewire.sec.pid", "77"), ("application.process.binary", "cue")]));
    stream(&mut graph, 2, 1, &[]);
    sink(&mut graph, 30, "speakers");
    graph
}

/// A client, as the registry tells of it and then the client itself.
pub fn client(graph: &mut Graph, id: u32, binary: &str, title: &str) {
    graph.client(id, props(&[("pipewire.sec.pid", "500"), ("application.name", title)]));
    graph.client(id, props(&[("application.process.binary", binary)]));
}

/// A stereo stream of a client, with its two ports (see [`port`]).
pub fn stream(graph: &mut Graph, id: u32, client: u32, more: &[(&str, &str)]) {
    let of = client.to_string();
    graph.node(id, props(&[("media.class", PLAYING), ("client.id", &of), ("object.serial", &serial(id))]));
    graph.node(id, props(more));
    ports(graph, id, "out", &["FL", "FR"]);
}

/// A stereo output of the system.
pub fn sink(graph: &mut Graph, id: u32, name: &str) {
    let class = ("media.class", "Audio/Sink");
    graph.node(id, props(&[class, ("node.name", name), ("object.serial", &serial(id))]));
    ports(graph, id, "in", &["FL", "FR"]);
}

/// Serials are not the ids.
pub fn serial(id: u32) -> String {
    (id + 1000).to_string()
}

/// The id of a node's port.
pub fn port(node: u32, index: usize) -> u32 {
    10_000 + node * 10 + u32::try_from(index).unwrap()
}

/// Gives a node ports for these channels, the last one first.
pub fn ports(graph: &mut Graph, node: u32, direction: &str, channels: &[&str]) {
    for (index, channel) in channels.iter().enumerate().rev() {
        let of = props(&[
            ("node.id", &node.to_string()),
            ("port.id", &index.to_string()),
            ("port.direction", direction),
            ("audio.channel", channel),
        ]);
        graph.port(port(node, index), of);
    }
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

#[test]
fn a_stream_is_of_the_program_its_client_or_itself_names() {
    let mut graph = graph();
    client(&mut graph, 10, "/usr/lib/browser/browser-bin", "Browser");
    stream(&mut graph, 11, 10, &[]);
    stream(&mut graph, 12, 10, &[]);
    // Through the translation of PulseAudio's protocol, and one that has its number from a sandbox.
    client(&mut graph, 20, "pipewire-pulse", "Player");
    stream(&mut graph, 21, 20, &[("application.process.binary", "Player"), ("application.process.id", "77")]);
    // Run by something else.
    client(&mut graph, 40, "wine64-preloader", "game.exe");
    stream(&mut graph, 41, 40, &[]);
    // Known by its title only.
    graph.client(50, props(&[("application.name", "ALSA plug-in [beeper]")]));
    stream(&mut graph, 51, 50, &[]);
    let of = |name: &str| graph.streams_of(name).into_iter().collect::<Vec<_>>();
    assert_eq!(of("browser-bin"), [11, 12]);
    assert_eq!(of(" PLAYER "), [21]);
    assert_eq!(of("game.exe"), [41]);
    assert_eq!(of("beeper"), [51]);
    assert!(of("wine64-preloader").is_empty() && of("Browser").is_empty() && of("speakers").is_empty());
}

#[test]
fn this_program_is_never_found() {
    let mut graph = graph();
    // Its own output, also where only the process or only the name tells.
    graph.client(5, props(&[("pipewire.sec.pid", "77"), ("application.process.binary", "other")]));
    stream(&mut graph, 6, 5, &[]);
    client(&mut graph, 7, "Cue", "Cue");
    stream(&mut graph, 8, 7, &[]);
    assert!(graph.streams_of("cue").is_empty() && graph.streams_of("other").is_empty());
    assert!(graph.programs().is_empty());
    assert!(matches!(graph.find("CUE", none), Err(AudioError::ProgramOwn)));
}

/// It runs if it plays, is connected, or is a process.
#[test]
fn a_program_is_found_without_a_stream() {
    let mut graph = graph();
    assert_eq!(graph.find("player", none).unwrap(), None);
    let running = || BTreeSet::from(["Player".to_owned(), "shell".to_owned()]);
    assert_eq!(graph.find("player", running).unwrap().as_deref(), Some("Player"));
    client(&mut graph, 10, "player", "A Player");
    let title = |graph: &Graph| graph.find("player", none).unwrap();
    assert_eq!(title(&graph).as_deref(), Some("A Player"));
    stream(&mut graph, 11, 10, &[("application.name", "The Player")]);
    assert_eq!(title(&graph).as_deref(), Some("The Player"));
    graph.removed(11);
    graph.removed(10);
    assert_eq!(title(&graph), None);
}

#[test]
fn programs_with_streams_are_listed_once_and_those_that_play_first() {
    let mut graph = graph();
    client(&mut graph, 10, "browser", "Browser");
    client(&mut graph, 20, "player", "A Player");
    client(&mut graph, 40, "chat", "Chat");
    stream(&mut graph, 11, 10, &[]);
    stream(&mut graph, 12, 10, &[]);
    stream(&mut graph, 21, 20, &[]);
    graph.node_runs(12, true);
    let listed: Vec<_> = graph.programs().into_iter().map(|p| (p.name, p.title, p.playing)).collect();
    let line = |name: &str, title: &str, playing| (name.to_owned(), title.to_owned(), playing);
    assert_eq!(listed, [line("browser", "Browser", true), line("player", "A Player", false)]);
}

#[test]
fn the_front_channels_are_taken_or_the_first_two() {
    let mut graph = graph();
    let mut sides = |id: u32, channels: &[&str]| {
        ports(&mut graph, id, "out", channels);
        graph.sides(id, Direction::Out).map(|ports| ports.map(|of| of - port(id, 0)))
    };
    assert_eq!(sides(100, &["FL", "FR"]), Some([0, 1]));
    assert_eq!(sides(101, &["FC", "LFE", "FR", "FL"]), Some([3, 2]));
    assert_eq!(sides(102, &["MONO"]), Some([0, 0]));
    assert_eq!(sides(103, &["AUX0", "AUX1", "AUX2"]), Some([0, 1]));
    assert_eq!(sides(104, &[]), None);
    assert_eq!(sides(105, &["FL"]), None, "the other one is still to come");
    // The ports to listen to a sink are none to take from.
    graph.port(9, props(&[("node.id", "30"), ("port.direction", "out"), ("port.monitor", "true")]));
    assert_eq!(graph.sides(30, Direction::Out), None);
}

#[test]
fn targets_are_known_while_a_session_manager_is_there() {
    let mut graph = graph();
    client(&mut graph, 10, "player", "Player");
    stream(&mut graph, 11, 10, &[]);
    stream(&mut graph, 12, 10, &[("node.dont-fallback", "true")]);
    assert!(graph.can_be_moved(11) && !graph.can_be_moved(12));
    graph.metadata(11, Some("target.object"), Some("Spa:Id"), Some(&serial(30)));
    graph.metadata(11, Some("target.node"), Some("Spa:Id"), Some("30"));
    let target = graph.target(11).unwrap().clone();
    assert_eq!(target, graph.target_to(30).unwrap());
    assert!(!graph.is_gone(&target) && !graph.is_taken_over(&target));
    graph.removed(30);
    assert!(graph.is_gone(&target));
    let named = |value: &str| Target { kind: None, value: value.into() };
    assert!(!graph.is_gone(&named("speakers")) && !graph.is_gone(&named("-1")));
    assert!(graph.is_taken_over(&named("jq-player-input-5-0")));
    graph.metadata(11, None, None, None);
    assert_eq!(graph.target(11), None);
    graph.metadata(11, Some("target.object"), None, Some("speakers"));
    graph.manager(false);
    assert!(graph.target(11).is_none() && !graph.can_be_moved(11));
}

/// Whatever it is linked to besides: what captures it, or the node it is taken over with.
#[test]
fn a_program_is_heard_on_the_outputs_it_is_linked_to() {
    let mut graph = graph();
    client(&mut graph, 10, "player", "Player");
    stream(&mut graph, 11, 10, &[]);
    sink(&mut graph, 31, "headset");
    graph.node(31, props(&[("node.description", "A Headset"), ("media.class", "Audio/Sink/Virtual")]));
    sink(&mut graph, 32, "jq-player-input-5-0");
    graph.node(33, props(&[("media.class", "Stream/Input/Audio"), ("node.name", "recorder")]));
    let link = |graph: &mut Graph, id: u32, from: u32, to: u32| {
        let ends = [("link.output.node", from.to_string()), ("link.input.node", to.to_string())];
        graph.link(id, &ends.map(|(key, value)| (key.to_owned(), value)).into());
    };
    let of = |graph: &Graph| {
        let sound = graph.direct_sound("player");
        let outputs: Vec<_> = sound.outputs.into_iter().map(|o| (o.name, o.id, o.is_default)).collect();
        (outputs, sound.muted)
    };
    let headset = |is_default| ("A Headset".to_owned(), "pipewire:headset".to_owned(), is_default);
    let speakers = |is_default| ("speakers".to_owned(), "pipewire:speakers".to_owned(), is_default);
    // Ours is not its.
    link(&mut graph, 50, 2, 30);
    for (id, to) in [(51, 31), (52, 31), (53, 32), (54, 33)] {
        link(&mut graph, id, 11, to);
    }
    assert_eq!(of(&graph), (vec![], false), "it plays nothing");
    graph.node_runs(11, true);
    assert_eq!(of(&graph), (vec![headset(false)], false));
    link(&mut graph, 55, 11, 30);
    graph.default_sink(Some("speakers".into()));
    assert_eq!(of(&graph), (vec![headset(false), speakers(true)], false));
    graph.node_silent(31, true);
    assert_eq!(of(&graph), (vec![speakers(true)], false));
    graph.node_silent(11, true);
    assert_eq!(of(&graph), (vec![], true));
    graph.node_silent(11, false);
    graph.removed(55);
    assert_eq!(of(&graph), (vec![], false));
    // Muted, that is known also where it is linked to nothing.
    for id in [51, 52, 53, 54] {
        graph.removed(id);
    }
    graph.node_silent(11, true);
    assert_eq!(of(&graph), (vec![], true));
}

#[test]
fn this_program_playing_into_its_own_node_is_noticed() {
    let mut graph = graph();
    client(&mut graph, 10, "player", "Player");
    stream(&mut graph, 11, 10, &[]);
    sink(&mut graph, 60, "jq-player-input-77-0");
    let link = |from: &str, to: &str| props(&[("link.output.node", from), ("link.input.node", to)]);
    graph.link(70, &link("11", "60"));
    graph.link(71, &link("2", "30"));
    assert!(!graph.is_fed_back(60), "the captured program plays there, this one elsewhere");
    graph.link(72, &link("2", "60"));
    assert!(graph.is_fed_back(60));
    graph.removed(72);
    assert!(!graph.is_fed_back(60));
}

#[test]
fn a_path_ends_in_the_name() {
    assert_eq!(file_name("/usr/bin/player"), "player");
    assert_eq!(file_name("/opt/a player/player.bin (deleted)"), "player.bin");
    assert_eq!(file_name("player"), "player");
}

/// Streams that come and go are no change of the devices, nor are the nodes that programs are taken over with.
#[test]
fn only_devices_change_the_devices() {
    let mut graph = graph();
    let before = graph.devices();
    client(&mut graph, 3, "player", "Player");
    stream(&mut graph, 4, 3, &[]);
    sink(&mut graph, 40, &format!("{OWN_NODES}1"));
    assert_eq!(graph.devices(), before);
    graph.node(31, props(&[("media.class", "Audio/Source"), ("node.name", "mic")]));
    let with_mic = graph.devices();
    assert_ne!(with_mic, before);
    graph.default_source(Some("mic".into()));
    assert_ne!(graph.devices(), with_mic);
    graph.default_source(None);
    graph.removed(31);
    assert_eq!(graph.devices(), before);
}
