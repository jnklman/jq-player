//! What cpal does not tell of PipeWire's graph: the sink and the source behind the default nodes, which claim stereo
//! whatever those have, and which nodes are sources, as cpal lists other programs' capture streams as inputs too.

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;
use std::time::Duration;

use pipewire as pw;
use pw::context::ContextRc;
use pw::core::PW_ID_CORE;
use pw::main_loop::MainLoopRc;
use pw::metadata::{Metadata, MetadataListener};
use pw::types::ObjectType;

/// Gives up when the server does not answer in time.
const TIMEOUT: Duration = Duration::from_millis(500);

/// Node names, e.g. "alsa_output.usb-…".
#[derive(Clone, Debug, Default)]
pub struct Graph {
    /// The default audio sink.
    pub sink: Option<String>,
    /// The default audio source; a sink's name if its monitor is meant.
    pub source: Option<String>,
    /// All audio sources.
    pub sources: Vec<String>,
    /// A session manager runs and has told all of its defaults, so one that is `None` is not there.
    pub told: bool,
}

impl Graph {
    /// Whether there is surely no default source, not even a sink's monitor.
    pub fn has_no_source(&self) -> bool {
        self.told && self.source.is_none()
    }
}

/// Keeps libpipewire ready, which counts the calls; balanced like cpal's own guard.
pub struct Init(());

impl Init {
    pub fn new() -> Self {
        // SAFETY: may be called at any time and from any thread.
        unsafe { pw::sys::pw_init(ptr::null_mut(), ptr::null_mut()) };
        Self(())
    }
}

impl Drop for Init {
    fn drop(&mut self) {
        // SAFETY: the counterpart of the call in `new`; whoever holds this lets go of all else of PipeWire first.
        unsafe { pw::sys::pw_deinit() };
    }
}

/// Asks the server; empty if it does not answer.
pub fn graph() -> Graph {
    query().unwrap_or_default()
}

fn query() -> Option<Graph> {
    let _init = Init::new();
    let mainloop = MainLoopRc::new(None).ok()?;
    let context = ContextRc::new(&mainloop, None).ok()?;
    let core = context.connect_rc(None).ok()?;
    let registry = core.get_registry_rc().ok()?;

    let graph: Rc<RefCell<Graph>> = Rc::default();
    let bound: Rc<RefCell<Option<(Metadata, MetadataListener)>>> = Rc::default();
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (registry, graph, bound) = (registry.clone(), graph.clone(), bound.clone());
            move |global| {
                if global.type_ == ObjectType::Node
                    && let Some(props) = &global.props
                    && props.get("media.class").is_some_and(is_source)
                    && let Some(name) = props.get("node.name")
                {
                    graph.borrow_mut().sources.push(name.to_string());
                }
                let is_default = global.type_ == ObjectType::Metadata
                    && global.props.is_some_and(|p| p.get("metadata.name") == Some("default"));
                let Some(metadata) = is_default.then(|| registry.bind::<Metadata, _>(global).ok()).flatten()
                else {
                    return;
                };
                let graph = graph.clone();
                let listener = metadata
                    .add_listener_local()
                    .property(move |_subject, key, _type, value| {
                        match key {
                            Some("default.audio.sink") => graph.borrow_mut().sink = value.and_then(node_name),
                            Some("default.audio.source") => {
                                graph.borrow_mut().source = value.and_then(node_name);
                            }
                            _ => {}
                        }
                        0
                    })
                    .register();
                *bound.borrow_mut() = Some((metadata, listener));
            }
        })
        .register();

    // The first round trip delivers the globals (and binds the metadata),
    // the second its properties.
    let pending = Rc::new(Cell::new(Some(core.sync(0).ok()?)));
    let rounds = Rc::new(Cell::new(0));
    let has_answered = Rc::new(Cell::new(false));
    let _core_listener = core
        .add_listener_local()
        .done({
            let (core, mainloop, has_answered) = (core.clone(), mainloop.clone(), has_answered.clone());
            move |id, seq| {
                if id != PW_ID_CORE || pending.get() != Some(seq) {
                    return;
                }
                rounds.set(rounds.get() + 1);
                if rounds.get() == 1 {
                    pending.set(core.sync(0).ok());
                }
                has_answered.set(rounds.get() > 1);
                if rounds.get() > 1 || pending.get().is_none() {
                    mainloop.quit();
                }
            }
        })
        .register();
    let timer = mainloop.loop_().add_timer({
        let mainloop = mainloop.clone();
        move |_| mainloop.quit()
    });
    timer.update_timer(Some(TIMEOUT), None).into_result().ok()?;
    mainloop.run();
    let mut graph = graph.take();
    graph.told = has_answered.get() && bound.borrow().is_some();
    Some(graph)
}

/// Also "Audio/Source/Virtual", but not the internal ones, which are hidden from pickers.
fn is_source(media_class: &str) -> bool {
    let kind = media_class.strip_suffix("/Virtual").unwrap_or(media_class);
    matches!(kind, "Audio/Source" | "Audio/Duplex")
}

/// The name in the value of a default node's metadata: `{"name":"alsa_output.…"}`.
pub fn node_name(value: &str) -> Option<String> {
    let rest = value.split_once("\"name\"")?.1.trim_start().strip_prefix(':')?.trim_start();
    let name = rest.strip_prefix('"')?.split('"').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Graph, is_source, node_name};

    #[test]
    fn no_source_is_only_believed_of_a_session_manager_that_has_told_all() {
        let graph = |source: Option<&str>, told| Graph {
            source: source.map(str::to_owned),
            told,
            ..Graph::default()
        };
        assert!(graph(None, true).has_no_source());
        assert!(!graph(None, false).has_no_source());
        assert!(!graph(Some("alsa_input.usb-X"), true).has_no_source());
    }

    #[test]
    fn sources_are_told_from_streams() {
        assert!(is_source("Audio/Source") && is_source("Audio/Source/Virtual") && is_source("Audio/Duplex"));
        assert!(!is_source("Audio/Sink") && !is_source("Stream/Input/Audio"));
        assert!(!is_source("Audio/Source/Internal"));
    }

    #[test]
    fn parses_node_name() {
        assert_eq!(
            node_name(r#"{"name":"alsa_output.usb-X.pro-output-0"}"#).as_deref(),
            Some("alsa_output.usb-X.pro-output-0")
        );
        assert_eq!(node_name(r#"{ "name": "a" }"#).as_deref(), Some("a"));
        assert_eq!(node_name("{}"), None);
    }
}
