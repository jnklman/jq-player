//! What has to be done to PipeWire's graph so that a program is captured, and what to undo: decided from what the
//! [`Graph`] shows, carried out by `linux.rs`.
//!
//! What captures the program is a node of ours. In a **copy** its streams are linked to it in addition; they keep playing
//! where they do. Links go with the client that made them.
//!
//! To **take it over** the node is a sink, and the session manager is told that it is the streams' target, which is what
//! a system's volume mixer does to move a stream. So the streams play there and nowhere else, new ones as soon as they
//! are seen. When the capture ends, each target is put back to what it was. If jQ Player is killed that is left out, but
//! the sink goes with it, and a session manager plays a stream whose target is not there on the default output.
//!
//! - A stream that somebody moves elsewhere meanwhile is left to them, until it comes back.
//! - Session managers remember the target of a program and give it to its next stream, also just after that has come. So
//!   for [`SETTLING`] another target is taken as what was before, and ours is set again.
//! - A stream that cannot be moved ([`Graph::can_be_moved`]), or is not in spite of its target, is copied: it is heard
//!   twice then, but not missing.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use super::graph::{Graph, Target, Wire};

/// Until a stream has to be where it was told to go.
const SETTLING: Duration = Duration::from_secs(2);

/// A change to the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Link(Wire),
    /// Takes a link of ours away.
    Unlink(Wire),
    /// Sets where a stream goes; `None`: wherever the session manager puts it.
    Move {
        stream: u32,
        to: Option<Target>,
    },
}

/// A stream that was told to go to our sink.
struct Taken {
    /// Where it was to go before.
    before: Option<Target>,
    /// Its target as last seen.
    seen: Option<Target>,
    since: Instant,
    /// Our target has been its target.
    settled: bool,
    /// Somebody has moved it elsewhere.
    left: bool,
    /// Moving it did not work.
    copied: bool,
}

/// The capture of one program.
pub(super) struct Tap {
    /// The program's executable.
    name: String,
    take_over: bool,
    /// Our links.
    wires: BTreeSet<Wire>,
    taken: BTreeMap<u32, Taken>,
    /// Where a stream of the program was to go before, for those of which that is not known, as they were given our sink
    /// from the start.
    usual: Option<Target>,
    /// See [`Graph::managers`].
    managers: u32,
}

impl Tap {
    pub(super) fn new(name: String, take_over: bool) -> Self {
        Self { name, take_over, wires: BTreeSet::new(), taken: BTreeMap::new(), usual: None, managers: 0 }
    }

    /// Forgets what had one of these ids, see [`Graph::take_gone`]: PipeWire gives them out again at once, so the next
    /// stream of a player may have the id of the last one, with nothing seen in between.
    pub(super) fn forget(&mut self, gone: &BTreeSet<u32>) -> Vec<Step> {
        self.taken.retain(|stream, _| !gone.contains(stream));
        let is_gone = |wire: &Wire| {
            [wire.from_node, wire.from_port, wire.to_node, wire.to_port].iter().any(|id| gone.contains(id))
        };
        let wires = std::mem::take(&mut self.wires);
        let (lost, left) = wires.into_iter().partition(is_gone);
        self.wires = left;
        BTreeSet::into_iter(lost).map(Step::Unlink).collect()
    }

    /// What is to be done now for the program's streams to play into the node `ours`. For every change of the graph, and
    /// now and then without one.
    pub(super) fn steps(&mut self, graph: &Graph, ours: u32, now: Instant) -> Vec<Step> {
        let mut steps = Vec::new();
        let streams = graph.streams_of(&self.name);
        self.taken.retain(|stream, _| streams.contains(stream));
        if self.managers != graph.managers() {
            // A new session manager knows nothing of what the last one was told.
            self.managers = graph.managers();
            self.taken.clear();
        }
        // (Before the node has its ports there is nothing to link to either.)
        let sink = graph.target_to(ours).filter(|_| self.take_over && graph.is_ready(ours));
        let mut wanted = BTreeSet::new();
        for stream in streams {
            let to_be_copied = match &sink {
                Some(sink) if graph.can_be_moved(stream) => {
                    self.take(graph, stream, sink, ours, now, &mut steps)
                }
                _ => true,
            };
            if to_be_copied {
                wanted.extend(graph.wires(stream, ours));
            }
        }
        steps.extend(self.wires.difference(&wanted).copied().map(Step::Unlink));
        steps.extend(wanted.difference(&self.wires).copied().map(Step::Link));
        self.wires = wanted;
        steps
    }

    /// Has a stream go to `sink`, the node `ours`. Whether it has to be copied instead.
    fn take(
        &mut self,
        graph: &Graph,
        stream: u32,
        sink: &Target,
        ours: u32,
        now: Instant,
        steps: &mut Vec<Step>,
    ) -> bool {
        let current = graph.target(stream);
        let is_ours = current.is_some_and(|current| current.value == sink.value);
        let is_new = !self.taken.contains_key(&stream);
        let taken = self.taken.entry(stream).or_insert_with(|| Taken {
            before: None,
            seen: None,
            since: now,
            settled: false,
            left: false,
            copied: false,
        });
        let is_settling = now.saturating_duration_since(taken.since) < SETTLING;
        if is_ours {
            if is_new {
                taken.before = self.usual.clone();
            }
            (taken.settled, taken.left) = (true, false);
        } else if is_new || (is_settling && current != taken.seen.as_ref()) {
            taken.before = match current {
                Some(current) if graph.is_taken_over(current) => self.usual.clone(),
                Some(current) => {
                    self.usual = Some(current.clone());
                    Some(current.clone())
                }
                None => None,
            };
            steps.push(Step::Move { stream, to: Some(sink.clone()) });
        } else if !is_settling && taken.settled {
            taken.left = true;
        }
        taken.seen = current.cloned();
        if !is_settling && !taken.left && !taken.copied {
            taken.copied = !graph.are_linked(stream, ours);
        }
        taken.copied && !taken.left
    }

    /// What puts back the targets that were changed. The links go with the client.
    pub(super) fn undo(&mut self, graph: &Graph) -> Vec<Step> {
        let taken = std::mem::take(&mut self.taken);
        taken
            .into_iter()
            .filter(|(_, taken)| !taken.left)
            .map(|(stream, taken)| Step::Move {
                stream,
                to: taken.before.filter(|before| !graph.is_gone(before)),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
