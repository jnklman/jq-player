use super::super::OWN_NODES;
use super::super::graph::tests::{client, graph, port, ports, serial, sink, stream};
use super::*;

/// The node that captures.
const OURS: u32 = 60;
/// The output streams play on by themselves.
const SPEAKERS: u32 = 30;

/// PipeWire with a session manager that does as it is told.
struct World {
    graph: Graph,
    tap: Tap,
    now: Instant,
    /// Whether the session manager moves streams.
    moves: bool,
    /// Our links.
    wires: BTreeSet<Wire>,
}

impl World {
    /// The program "player" (10) with the stream 11; the node that captures is not there yet.
    fn new(take_over: bool) -> Self {
        let mut graph = graph();
        client(&mut graph, 10, "player", "Player");
        stream(&mut graph, 11, 10, &[]);
        let mut world = Self {
            graph,
            tap: Tap::new("player".into(), take_over),
            now: Instant::now(),
            moves: true,
            wires: BTreeSet::new(),
        };
        world.route(11);
        world
    }

    fn captured(take_over: bool) -> Self {
        let mut world = Self::new(take_over);
        world.make_sink(OURS);
        world.run();
        world
    }

    fn make_sink(&mut self, id: u32) {
        sink(&mut self.graph, id, &format!("{OWN_NODES}{id}"));
    }

    /// One look of the tap, carried out.
    fn step(&mut self) -> Vec<Step> {
        let mut steps = self.tap.forget(&self.graph.take_gone());
        steps.extend(self.tap.steps(&self.graph, OURS, self.now));
        self.carry_out(&steps);
        steps
    }

    /// Until there is nothing more to do.
    fn run(&mut self) {
        for _ in 0..5 {
            if self.step().is_empty() {
                return;
            }
        }
        panic!("it never ends");
    }

    fn later(&mut self) {
        self.run();
        self.now += SETTLING;
        self.run();
    }

    fn carry_out(&mut self, steps: &[Step]) {
        for step in steps {
            match step {
                Step::Link(wire) => assert!(self.wires.insert(*wire), "linked twice"),
                Step::Unlink(wire) => assert!(self.wires.remove(wire), "not linked"),
                Step::Move { stream, to } => {
                    let kind = to.as_ref().and_then(|to| to.kind.as_deref());
                    let value = to.as_ref().map(|to| to.value.as_str());
                    self.graph.metadata(*stream, Some("target.object"), kind, value);
                    self.route(*stream);
                }
            }
        }
    }

    /// Somebody else sets a stream's target.
    fn set(&mut self, stream: u32, to: Option<&str>) {
        let to = to.map(|to| Target { kind: Some("Spa:Id".into()), value: to.into() });
        self.carry_out(&[Step::Move { stream, to }]);
    }

    /// The session manager links a stream to its target, else to the speakers.
    fn route(&mut self, stream: u32) {
        let target = self.graph.target(stream).map(|target| target.value.clone());
        let to = [SPEAKERS, OURS, 31, 61].into_iter().find(|&node| target == Some(serial(node)));
        let to = to.filter(|_| self.moves).unwrap_or(SPEAKERS);
        let ends = [("link.output.node", stream), ("link.input.node", to)];
        let link = ends.map(|(key, node)| (key.to_owned(), node.to_string())).into();
        self.graph.link(20_000 + stream, &link);
    }

    fn target(&self, stream: u32) -> Option<&str> {
        self.graph.target(stream).map(|target| target.value.as_str())
    }

    fn end(&mut self) {
        let steps = self.tap.undo(&self.graph);
        self.carry_out(&steps);
    }
}

fn wires(stream: u32) -> BTreeSet<Wire> {
    let wire = |side| Wire {
        from_node: stream,
        from_port: port(stream, side),
        to_node: OURS,
        to_port: port(OURS, side),
    };
    [wire(0), wire(1)].into()
}

#[test]
fn a_copy_is_linked_in_addition_and_moves_nothing() {
    let mut world = World::new(false);
    assert!(world.step().is_empty(), "our node is not ready");
    world.make_sink(OURS);
    world.run();
    assert_eq!(world.wires, wires(11));
    // New streams join, those that are gone leave.
    stream(&mut world.graph, 12, 10, &[]);
    stream(&mut world.graph, 13, 1, &[]);
    world.later();
    assert_eq!(world.wires, &wires(11) | &wires(12));
    world.graph.removed(11);
    world.run();
    assert_eq!(world.wires, wires(12));
    assert_eq!(world.target(12), None);
    assert!(world.tap.undo(&world.graph).is_empty());
}

/// A session manager gives a stream other ports when its output has other channels.
#[test]
fn a_copy_follows_the_ports() {
    let mut world = World::captured(false);
    (0..2).for_each(|side| world.graph.removed(port(11, side)));
    world.run();
    assert!(world.wires.is_empty());
    ports(&mut world.graph, 11, "out", &["MONO"]);
    world.run();
    let links: Vec<_> = world.wires.iter().map(|wire| (wire.from_port, wire.to_port)).collect();
    let one = port(11, 0);
    assert_eq!(links, [(one, port(OURS, 0)), (one, port(OURS, 1))], "on both sides");
}

#[test]
fn a_program_taken_over_plays_nowhere_else_until_the_end() {
    let mut world = World::new(true);
    sink(&mut world.graph, 31, "headphones");
    world.set(11, Some(&serial(31)));
    assert!(world.step().is_empty(), "our sink is not ready");
    world.make_sink(OURS);
    world.run();
    assert_eq!(world.target(11), Some(serial(OURS).as_str()));
    // A new stream as well.
    stream(&mut world.graph, 12, 10, &[]);
    world.route(12);
    world.later();
    assert!(world.graph.are_linked(11, OURS) && world.graph.are_linked(12, OURS));
    assert!(world.wires.is_empty(), "the session manager links them");
    world.end();
    assert_eq!((world.target(11), world.target(12)), (Some(serial(31).as_str()), None));
    assert!(world.tap.undo(&world.graph).is_empty(), "once");
}

/// The tap waits for what it has asked for instead of asking again.
#[test]
fn a_move_is_asked_for_once() {
    let mut world = World::new(true);
    world.make_sink(OURS);
    assert_eq!(world.tap.steps(&world.graph, OURS, world.now).len(), 1);
    assert!(world.tap.steps(&world.graph, OURS, world.now).is_empty(), "no answer yet");
    // Ended before that has come: it is put back all the same.
    assert_eq!(world.tap.undo(&world.graph), [Step::Move { stream: 11, to: None }]);
}

#[test]
fn a_stream_moved_by_somebody_else_is_left_alone() {
    let mut world = World::captured(true);
    world.later();
    world.set(11, Some(&serial(31)));
    world.later();
    assert_eq!(world.target(11), Some(serial(31).as_str()));
    assert!(world.wires.is_empty());
    assert!(world.tap.undo(&world.graph).is_empty());

    // Also one that was given back to the default output; another stream is still taken.
    let mut world = World::captured(true);
    world.later();
    world.set(11, None);
    stream(&mut world.graph, 12, 10, &[]);
    world.later();
    assert_eq!((world.target(11), world.target(12)), (None, Some(serial(OURS).as_str())));
    // And back to us.
    world.set(11, Some(&serial(OURS)));
    world.later();
    world.end();
    assert_eq!((world.target(11), world.target(12)), (None, None));
}

/// The session manager gives a new stream the target it remembers, maybe after we have set ours.
#[test]
fn a_remembered_target_is_what_was_before() {
    let mut world = World::captured(true);
    sink(&mut world.graph, 31, "headphones");
    world.run();
    world.set(11, Some(&serial(31)));
    world.later();
    assert_eq!(world.target(11), Some(serial(OURS).as_str()));
    // From now on it remembers ours. That is not put back, but what the program had.
    stream(&mut world.graph, 12, 10, &[]);
    world.set(12, Some(&serial(OURS)));
    world.later();
    world.end();
    let headphones = Some(serial(31));
    assert_eq!((world.target(11), world.target(12)), (headphones.as_deref(), headphones.as_deref()));
}

/// Of another copy of this program, or one that was opened anew before the last one had closed.
#[test]
fn a_sink_that_takes_over_is_nothing_to_go_back_to() {
    let mut world = World::new(true);
    world.make_sink(61);
    world.set(11, Some(&serial(61)));
    world.make_sink(OURS);
    world.later();
    assert_eq!(world.target(11), Some(serial(OURS).as_str()));
    world.end();
    assert_eq!(world.target(11), None);
}

#[test]
fn an_output_that_is_gone_is_nothing_to_go_back_to() {
    let mut world = World::new(true);
    sink(&mut world.graph, 31, "headphones");
    world.set(11, Some(&serial(31)));
    world.make_sink(OURS);
    world.later();
    world.graph.removed(31);
    world.end();
    assert_eq!(world.target(11), None);
}

/// Rather heard twice than missing.
#[test]
fn a_stream_that_cannot_be_moved_is_copied() {
    let mut world = World::captured(true);
    stream(&mut world.graph, 12, 10, &[("node.dont-move", "true")]);
    world.run();
    assert_eq!((world.target(12), &world.wires), (None, &wires(12)));

    // It has the target, but the session manager does not move it.
    let mut world = World::new(true);
    world.moves = false;
    world.make_sink(OURS);
    world.run();
    assert!(world.wires.is_empty(), "it may take a while");
    world.later();
    assert_eq!(world.wires, wires(11));
    world.later();
    assert_eq!(world.wires, wires(11));
    world.end();
    assert_eq!(world.target(11), None);
}

/// Another session manager knows nothing of the targets.
#[test]
fn a_new_session_manager_is_told_again() {
    let mut world = World::captured(true);
    world.later();
    world.graph.manager(false);
    world.run();
    assert_eq!(world.wires, wires(11), "nobody could move it");
    world.graph.manager(true);
    world.later();
    assert_eq!((world.target(11), world.wires.len()), (Some(serial(OURS).as_str()), 0));
    world.end();
    assert_eq!(world.target(11), None);
}

#[test]
fn a_stream_with_the_id_of_the_last_one_is_captured_as_well() {
    for take_over in [false, true] {
        let mut world = World::captured(take_over);
        world.later();
        // Both between two looks, as when a player goes on to its next song.
        world.graph.removed(11);
        world.graph.removed(20_011);
        world.wires.retain(|wire| wire.from_node != 11);
        stream(&mut world.graph, 11, 10, &[]);
        world.route(11);
        let steps = world.tap.forget(&world.graph.take_gone());
        assert_eq!(steps.len(), if take_over { 0 } else { 2 }, "the links are let go of");
        world.run();
        if take_over {
            assert_eq!(world.target(11), Some(serial(OURS).as_str()));
        } else {
            assert_eq!(world.wires, wires(11));
        }
        world.end();
        assert_eq!(world.target(11), None);
    }
}
