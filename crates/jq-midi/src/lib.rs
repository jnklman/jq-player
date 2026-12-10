//! MIDI ports via midir. Incoming messages go straight to a callback (the
//! show thread's queue), so MIDI control never depends on the UI; MIDI cues
//! send through an output port.

use jq_i18n::Detail;
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

const CLIENT_NAME: &str = "jQ Player";

/// An open input port; dropping it closes the port.
pub struct MidiIn {
    _connection: MidiInputConnection<()>,
    name: String,
}

impl MidiIn {
    /// Opens the input port `wanted` (see `find_port`); every message is passed to `on_message`.
    pub fn connect(wanted: &str, mut on_message: impl FnMut(&[u8]) + Send + 'static) -> Result<Self, Detail> {
        let mut input =
            MidiInput::new(CLIENT_NAME).map_err(|e| Detail::MidiUnavailable { error: e.to_string() })?;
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
        let output =
            MidiOutput::new(CLIENT_NAME).map_err(|e| Detail::MidiUnavailable { error: e.to_string() })?;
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

/// The port named `wanted`, else the first whose name contains it (ignoring
/// case): one port's name is often part of another's ("Pad", "MIDIIN2 (Pad)").
fn find_port<P>(ports: impl Iterator<Item = (String, P)>, wanted: &str) -> Option<(String, P)> {
    let needle = wanted.to_lowercase();
    let mut part = None;
    for (name, port) in ports {
        let lower = name.to_lowercase();
        if lower == needle {
            return Some((name, port));
        }
        if part.is_none() && lower.contains(&needle) {
            part = Some((name, port));
        }
    }
    part
}

/// Names of all MIDI output ports.
pub fn output_ports() -> Result<Vec<String>, Detail> {
    let output =
        MidiOutput::new(CLIENT_NAME).map_err(|e| Detail::MidiUnavailable { error: e.to_string() })?;
    Ok(output.ports().iter().filter_map(|p| output.port_name(p).ok()).collect())
}

/// Names of all MIDI input ports.
pub fn input_ports() -> Result<Vec<String>, Detail> {
    let input = MidiInput::new(CLIENT_NAME).map_err(|e| Detail::MidiUnavailable { error: e.to_string() })?;
    Ok(input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect())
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
}
