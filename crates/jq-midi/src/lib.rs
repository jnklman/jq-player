//! MIDI ports via midir. Incoming messages go straight to a callback (the
//! show thread's queue), so MIDI control never depends on the UI; MIDI cues
//! send through an output port.

use jq_i18n::Detail;
use midir::{Ignore, InitError, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

const CLIENT_NAME: &str = "jQ Player";

fn unavailable(e: InitError) -> Detail {
    Detail::MidiUnavailable { error: e.to_string() }
}

/// An open input port; dropping it closes the port.
pub struct MidiIn {
    _connection: MidiInputConnection<()>,
    name: String,
}

impl MidiIn {
    /// Opens the input port `wanted` (see `find_port`); every message is passed to `on_message`.
    pub fn connect(wanted: &str, mut on_message: impl FnMut(&[u8]) + Send + 'static) -> Result<Self, Detail> {
        let mut input = MidiInput::new(CLIENT_NAME).map_err(unavailable)?;
        // Clock and active sensing would only wake the show thread; SysEx
        // carries MIDI Show Control.
        input.ignore(Ignore::TimeAndActiveSense);
        let ports = input.ports().into_iter().filter_map(|p| Some((input.port_name(&p).ok()?, p)));
        let (name, port) =
            find_port(ports, wanted).ok_or_else(|| Detail::MidiNoInput { name: wanted.to_owned() })?;
        let connection = input
            .connect(&port, "jq-in", move |_, message, _| on_message(message), ())
            .map_err(|e| Detail::MidiInputError { name: name.clone(), error: e.to_string() })?;
        Ok(Self { _connection: connection, name })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// An open output port; dropping it closes the port.
pub struct MidiOut {
    connection: MidiOutputConnection,
    name: String,
}

impl MidiOut {
    /// Opens the output port `wanted` (see `find_port`).
    pub fn connect(wanted: &str) -> Result<Self, Detail> {
        let output = MidiOutput::new(CLIENT_NAME).map_err(unavailable)?;
        let ports = output.ports().into_iter().filter_map(|p| Some((output.port_name(&p).ok()?, p)));
        let (name, port) =
            find_port(ports, wanted).ok_or_else(|| Detail::MidiNoOutput { name: wanted.to_owned() })?;
        let connection = output
            .connect(&port, "jq-out")
            .map_err(|e| Detail::MidiOutputError { name: name.clone(), error: e.to_string() })?;
        Ok(Self { connection, name })
    }

    pub fn send(&mut self, message: &[u8]) -> Result<(), Detail> {
        self.connection
            .send(message)
            .map_err(|e| Detail::MidiOutputError { name: self.name.clone(), error: e.to_string() })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Whether one of the ports `names` would be opened for `wanted`.
pub fn is_there(names: &[String], wanted: &str) -> bool {
    find_port(names.iter().map(|name| (name.clone(), ())), wanted).is_some()
}

/// `name` without the address ALSA ports have at their end ("Pad:Pad MIDI 1 28:0"), which is another one each time a
/// device is plugged in.
fn without_address(name: &str) -> &str {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    match name.rsplit_once(' ') {
        Some((rest, address)) if address.split_once(':').is_some_and(|(a, b)| number(a) && number(b)) => rest,
        _ => name,
    }
}

/// The port named `wanted`, else the first whose name contains it (ignoring
/// case): one port's name is often part of another's ("Pad", "MIDIIN2 (Pad)").
/// Else the first that differs only by its address ([`without_address`]).
fn find_port<P>(ports: impl Iterator<Item = (String, P)>, wanted: &str) -> Option<(String, P)> {
    let needle = wanted.to_lowercase();
    let mut part = None;
    let mut moved = None;
    for (name, port) in ports {
        let lower = name.to_lowercase();
        if lower == needle {
            return Some((name, port));
        }
        if part.is_none() && lower.contains(&needle) {
            part = Some((name, port));
        } else if moved.is_none() && without_address(&lower) == without_address(&needle) {
            moved = Some((name, port));
        }
    }
    part.or(moved)
}

/// Names of all MIDI output ports.
pub fn output_ports() -> Result<Vec<String>, Detail> {
    OutputPorts::new().map(|ports| ports.names())
}

/// Names of all MIDI input ports.
pub fn input_ports() -> Result<Vec<String>, Detail> {
    InputPorts::new().map(|ports| ports.names())
}

/// Lists the input ports there are, each time anew.
pub struct InputPorts(MidiInput);

impl InputPorts {
    pub fn new() -> Result<Self, Detail> {
        MidiInput::new(CLIENT_NAME).map(Self).map_err(unavailable)
    }

    pub fn names(&self) -> Vec<String> {
        self.0.ports().iter().filter_map(|port| self.0.port_name(port).ok()).collect()
    }
}

/// Lists the output ports there are, each time anew.
pub struct OutputPorts(MidiOutput);

impl OutputPorts {
    pub fn new() -> Result<Self, Detail> {
        MidiOutput::new(CLIENT_NAME).map(Self).map_err(unavailable)
    }

    pub fn names(&self) -> Vec<String> {
        self.0.ports().iter().filter_map(|port| self.0.port_name(port).ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_is_found_by_its_name_before_a_part_of_it() {
        let find = |wanted: &str| {
            let ports = ["MIDIIN2 (Pad)", "Pad", "Keys 10", "Keys 1"];
            find_port(ports.iter().map(|name| name.to_string()).zip(0..), wanted).map(|(_, port)| port)
        };
        assert_eq!(find("pad"), Some(1));
        assert_eq!(find("Keys 1"), Some(3));
        assert_eq!(find("keys"), Some(2), "the first that contains it");
        assert_eq!(find("Organ"), None);
    }

    #[test]
    fn a_port_plugged_in_again_is_found_at_its_new_address() {
        let names = ["Pad 2:Pad 2 MIDI 1 32:0", "Pad:Pad MIDI 1 36:0"].map(str::to_owned);
        let find = |wanted: &str| find_port(names.iter().cloned().zip(0..), wanted).map(|(_, port)| port);
        assert_eq!(find("Pad:Pad MIDI 1 28:0"), Some(1));
        assert_eq!(find("Pad:Pad MIDI 1 32:0"), Some(1), "whatever has its old address");
        assert_eq!(find("Pad:Pad MIDI 2 28:0"), None);
        assert!(is_there(&names, "pad 2") && !is_there(&names, "Organ"));
        assert_eq!(without_address("Launchpad 10"), "Launchpad 10");
    }
}
