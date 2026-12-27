//! System MIDI port discovery for desktop hosts.

use crate::{Mapping, mapping::ULTRA};
use alloc::string::String;
use core::fmt;
use midir::{Ignore, MidiIO, MidiInput, MidiInputConnection, MidiInputPort, PortInfoError};
use std::io;

/// A change in the system MIDI input used by the controller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortChange {
    /// Opened the named input.
    Connected(String),
    /// Closed the named input after the matching port disappeared or changed.
    Disconnected(String),
}

impl fmt::Display for PortChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connected(name) => write!(f, "Connected {name}"),
            Self::Disconnected(name) => write!(f, "Disconnected {name}"),
        }
    }
}

/// Model and optional unit number reported by a MIDI endpoint.
///
/// Pair an input and an output only when both are unique and their IDs agree.
/// Two devices without unit numbers can still have the same ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControllerId {
    /// Controls and lamps for this model.
    pub mapping: &'static Mapping,
    /// Unit number from a controller name such as `DDJ-200_2`.
    pub unit: Option<u8>,
}

#[derive(PartialEq)]
struct Endpoint<P> {
    port: P,
    name: String,
    id: ControllerId,
}

/// A native MIDI input that follows a single supported controller.
pub struct ControllerInput {
    client_name: &'static str,
    discovery: MidiInput,
    only: Option<&'static Mapping>,
    source: Option<(Endpoint<MidiInputPort>, MidiInputConnection<()>)>,
}

impl fmt::Debug for ControllerInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControllerInput")
            .field("client_name", &self.client_name)
            .field("connected", &self.is_connected())
            .finish_non_exhaustive()
    }
}

impl ControllerInput {
    /// Open the system MIDI client. Call `poll` periodically on the same thread.
    ///
    /// # Errors
    /// Returns the platform error if MIDI initialization fails.
    pub fn new(client_name: &'static str) -> Result<Self, midir::InitError> {
        Ok(Self {
            client_name,
            discovery: MidiInput::new(client_name)?,
            only: None,
            source: None,
        })
    }

    /// Whether the input has an open connection.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.source.is_some()
    }

    /// The connected controller's model and unit, cleared on disconnect.
    #[must_use]
    pub fn identity(&self) -> Option<ControllerId> {
        self.source.as_ref().map(|(endpoint, _)| endpoint.id)
    }

    /// Names of the inputs currently visible to the system MIDI client.
    pub fn port_names(&self) -> impl Iterator<Item = String> + '_ {
        self.discovery
            .ports()
            .into_iter()
            .filter_map(|port| self.discovery.port_name(&port).ok())
    }

    /// Open or close the input when its endpoint changes. While connected, the
    /// handler receives the mapping, backend timestamp in µs, and message bytes.
    /// Endpoint replacement reports a disconnect before the next poll connects.
    ///
    /// # Errors
    /// Returns the MIDI error if opening the discovered port fails. Later polls retry.
    pub fn poll(
        &mut self,
        mut receive: impl FnMut(&'static Mapping, u64, &[u8]) + Send + 'static,
    ) -> io::Result<Option<PortChange>> {
        self.poll_with_ports(
            |_, _, mapping| move |time, bytes: &[u8]| receive(mapping, time, bytes),
            |_, _, _| {},
        )
    }

    /// Poll the input and report every visible endpoint, its name lookup, and
    /// whether it matches a mapping. Construct the packet handler only when
    /// opening a connection, with its selected port, name, and mapping.
    ///
    /// # Errors
    /// Returns the MIDI error if opening the discovered input fails.
    pub fn poll_with_ports<F: FnMut(u64, &[u8]) + Send + 'static>(
        &mut self,
        handler: impl FnOnce(&MidiInputPort, &str, &'static Mapping) -> F,
        inspect: impl FnMut(&MidiInputPort, Result<&str, PortInfoError>, bool),
    ) -> io::Result<Option<PortChange>> {
        // CoreMIDI delivers topology notifications on the run loop of the
        // thread which created its client. CLI and worker threads lack a GUI loop.
        #[cfg(target_os = "macos")]
        objc2::rc::autoreleasepool(|_| {
            use objc2_foundation::{NSDate, NSRunLoop};
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
        });
        let found = scan(&self.discovery, self.only, inspect);
        // The backend can reuse a port ID for another model or unit.
        if self.source.as_ref().map(|(current, _)| current) == found.as_ref() {
            return Ok(None);
        }
        if let Some((endpoint, _)) = self.source.take() {
            return Ok(Some(PortChange::Disconnected(endpoint.name)));
        }
        let Some(endpoint) = found else {
            return Ok(None);
        };
        let Endpoint { port, name, id } = &endpoint;
        let mut receive = handler(port, name, id.mapping);
        let mut client = MidiInput::new(self.client_name).map_err(|err| {
            io::Error::other(alloc::format!(
                "creating input client for {name} ({}): {err}",
                port.id()
            ))
        })?;
        client.ignore(Ignore::None);
        let connection = client
            .connect(
                port,
                "Controller input",
                move |time, bytes, ()| receive(time, bytes),
                (),
            )
            .map_err(|err| {
                io::Error::other(alloc::format!(
                    "connecting input {name} ({}): {err}",
                    port.id()
                ))
            })?;
        let change = PortChange::Connected(name.clone());
        self.source = Some((endpoint, connection));
        Ok(Some(change))
    }
}

/// Inspect all system MIDI inputs or outputs and return the sole supported
/// endpoint. The observer sees unreadable names and every ambiguous match.
pub fn scan_controller_ports<T: MidiIO>(
    client: &T,
    inspect: impl FnMut(&T::Port, Result<&str, PortInfoError>, bool),
) -> Option<(T::Port, String, ControllerId)> {
    scan(client, None, inspect).map(|p| (p.port, p.name, p.id))
}

fn scan<T: MidiIO>(
    client: &T,
    only: Option<&Mapping>,
    mut inspect: impl FnMut(&T::Port, Result<&str, PortInfoError>, bool),
) -> Option<Endpoint<T::Port>> {
    let mut matches = client.ports().into_iter().filter_map(|port| {
        let name = client.port_name(&port);
        let id = name
            .as_deref()
            .ok()
            .and_then(port_identity)
            .filter(|id| only.is_none_or(|model| model == id.mapping));
        inspect(&port, name.as_deref().map_err(|err| *err), id.is_some());
        Some(Endpoint {
            port,
            name: name.ok()?,
            id: id?,
        })
    });
    let first = matches.next()?;
    (matches.count() == 0).then_some(first)
}

fn port_identity(name: &str) -> Option<ControllerId> {
    // A model name can itself contain parentheses. Prefer a complete
    // match before interpreting them as delimiters around a port name.
    if let Some(id) = component_identity(name) {
        return Some(id);
    }
    // CoreMIDI reports a display name. ALSA includes client:port and the
    // sequencer address. Windows may put the device name in parentheses.
    // Repeated names must agree on both the model and the unit.
    let mut matches = name.split([':', '(', ')']).filter_map(component_identity);
    let first = matches.next()?;
    matches.all(|id| id == first).then_some(first)
}

fn component_identity(component: &str) -> Option<ControllerId> {
    // Try the complete name first. Strip only known trailing port labels,
    // one word at a time, so a longer model name wins over its prefix.
    let mut part = component.trim();
    loop {
        if let Some((mapping, unit)) = Mapping::from_midi_name(part.as_bytes()) {
            return Some(ControllerId { mapping, unit });
        }
        let (head, word) = part.rsplit_once(char::is_whitespace)?;
        if !word.bytes().all(|b| b.is_ascii_digit())
            && !["midi", "in", "out", "port", "group"]
                .iter()
                .any(|label| word.eq_ignore_ascii_case(label))
        {
            return None;
        }
        part = head.trim_end();
    }
}

/// Compatibility input restricted to the Hercules DJControl Mix Ultra.
/// Use [`ControllerInput`] to follow any supported controller.
#[derive(Debug)]
pub struct MixUltraInput(ControllerInput);

impl MixUltraInput {
    /// Open a system MIDI client restricted to this model.
    ///
    /// # Errors
    /// Returns the platform error if MIDI initialization fails.
    pub fn new(client_name: &'static str) -> Result<Self, midir::InitError> {
        Ok(Self(ControllerInput {
            only: Some(ULTRA),
            ..ControllerInput::new(client_name)?
        }))
    }

    /// Whether the input has an open connection.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.0.is_connected()
    }

    /// Names of all visible system MIDI inputs.
    pub fn port_names(&self) -> impl Iterator<Item = String> + '_ {
        self.0.port_names()
    }

    /// Poll for endpoint changes and deliver complete messages with timestamps in µs.
    ///
    /// # Errors
    /// Returns the MIDI error if opening the discovered port fails.
    pub fn poll(
        &mut self,
        receive: impl FnMut(u64, &[u8]) + Send + 'static,
    ) -> io::Result<Option<PortChange>> {
        self.poll_with_ports(|_, _| receive, |_, _, _| {})
    }

    /// Inspect all inputs and construct a handler on opening a connection.
    ///
    /// # Errors
    /// Returns the MIDI error if opening the discovered port fails.
    pub fn poll_with_ports<F: FnMut(u64, &[u8]) + Send + 'static>(
        &mut self,
        handler: impl FnOnce(&MidiInputPort, &str) -> F,
        inspect: impl FnMut(&MidiInputPort, Result<&str, PortInfoError>, bool),
    ) -> io::Result<Option<PortChange>> {
        self.0
            .poll_with_ports(|port, name, _| handler(port, name), inspect)
    }
}

/// Find a single Mix Ultra input or output, ignoring all other models.
pub fn mix_ultra_port<T: MidiIO>(client: &T) -> Option<T::Port> {
    scan_mix_ultra_ports(client, |_, _, _| {}).map(|(port, _)| port)
}

/// Inspect all system MIDI endpoints and select the sole Mix Ultra, if any.
pub fn scan_mix_ultra_ports<T: MidiIO>(
    client: &T,
    inspect: impl FnMut(&T::Port, Result<&str, PortInfoError>, bool),
) -> Option<(T::Port, String)> {
    scan(client, Some(ULTRA), inspect).map(|p| (p.port, p.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    struct MidiPorts<'a>(&'a [Result<&'a str, PortInfoError>]);

    impl MidiIO for MidiPorts<'_> {
        type Port = usize;
        fn ports(&self) -> Vec<usize> {
            (0..self.0.len()).collect()
        }
        fn port_count(&self) -> usize {
            self.0.len()
        }
        fn port_name(&self, port: &usize) -> Result<String, PortInfoError> {
            self.0[*port].map(String::from)
        }
    }

    #[test]
    fn reports_unreadable_and_ambiguous_endpoints_without_picking_a_transport() {
        let entries = [
            Err(PortInfoError::InvalidPort),
            Ok("Through"),
            Ok("DJControl Mix Ultra"),
            Ok("Hercules DJControl Mix Ultra"),
            Ok("Unrelated"),
        ];
        let mut observed = Vec::new();
        let selected = scan_mix_ultra_ports(&MidiPorts(&entries), |id, name, matched| {
            observed.push((*id, name.map(String::from), matched));
        });
        assert!(selected.is_none());
        assert_eq!(observed.len(), entries.len());
        assert_eq!(observed[0].1, Err(PortInfoError::InvalidPort));
        assert_eq!(observed.iter().filter(|p| p.2).count(), 2);
        assert_eq!(mix_ultra_port(&MidiPorts(&entries[..3])), Some(2));
        assert_eq!(mix_ultra_port(&MidiPorts(&entries[..2])), None);
    }

    #[test]
    fn mixed_models_are_ambiguous_but_legacy_scan_stays_model_specific() {
        let ports = MidiPorts(&[
            Ok("DDJ-200_2 MIDI In"),
            Ok("Hercules DJControl Mix Ultra"),
            Err(PortInfoError::InvalidPort),
        ]);
        let mut observed = Vec::new();
        assert!(
            scan_controller_ports(&ports, |_, name, matched| {
                observed.push((name.is_ok(), matched));
            })
            .is_none()
        );
        assert_eq!(observed, [(true, true), (true, true), (false, false)]);
        assert_eq!(mix_ultra_port(&ports), Some(1));
        let (_, name, id) = scan_controller_ports(&MidiPorts(&ports.0[..1]), |_, _, _| {})
            .expect("single controller");
        assert_eq!(name, "DDJ-200_2 MIDI In");
        assert_eq!(id.unit, Some(2));
        assert_eq!(Some(id.mapping), Mapping::from_ble_name(b"DDJ-200"));
        assert_eq!(Some(id), port_identity("DDJ-200_2 Out"));
        assert_ne!(Some(id), port_identity("DDJ-200_1 Out"));
        assert_ne!(Some(id), port_identity("DDJ-FLX2_2 Out"));
    }

    #[test]
    fn accepts_os_port_labels_and_rejects_unknown_or_conflicting_models() {
        for (port, model, unit) in [
            ("DDJ-200:DDJ-200 MIDI 1 32:0", "DDJ-200", None),
            ("Pioneer DJ DDJ-200 MIDI 1", "DDJ-200", None),
            ("AlphaTheta DDJ-FLX2_2 MIDI In", "DDJ-FLX2", Some(2)),
            ("MIDIIN2 (ddj-flx2_16)", "DDJ-FLX2", Some(16)),
            ("Hercules DJ Control Mix Port 1", "DJControl Mix", None),
            ("DJControl Mix Ultra MIDI Out", "DJControl Mix Ultra", None),
            ("DJControl Mix (Ultra) In", "DJControl Mix Ultra", None),
        ] {
            let id = port_identity(port).expect("supported port");
            assert_eq!(
                Some(id.mapping),
                Mapping::from_ble_name(model.as_bytes()),
                "{port}"
            );
            assert_eq!(id.unit, unit);
        }
        for name in [
            "DDJ-200_0",
            "DDJ-200_17 MIDI In",
            "DDJ-FLX2_01",
            "DDJ-200 Mk2",
            "DDJ-200:DDJ-FLX2",
            "DDJ-200_2:DDJ-200_1",
            "DJControl Mix (DJControl Mix Ultra)",
            "DJControl Mix Ultra MK2",
            "DJControl Mix Ultrasonic",
            "Through 32:0",
        ] {
            assert_eq!(port_identity(name), None, "{name}");
        }
    }

    #[test]
    fn a_reused_port_number_can_change_mapping_or_unit() {
        let discover = |name| scan(&MidiPorts(&[Ok(name)]), None, |_, _, _| {});
        let first = discover("DDJ-200_1");
        assert!(first.is_some() && first == discover("DDJ-200_1"));
        assert!(first != discover("DDJ-200_2"));
        assert!(first != discover("DDJ-FLX2_1"));
    }

    #[test]
    fn match_only_the_ultra_across_os_port_names() {
        for name in [
            "DJControl Mix Ultra",
            "Hercules DJControl Mix Ultra",
            "DJControl Mix Ultra MIDI 1",
            "DJControl Mix Ultra:DJControl Mix Ultra MIDI 1 32:0",
            "MIDIIN2 (DJCONTROL MIX ULTRA)",
            "DJControl Mix Ultra (2) group 1",
            "DJControl Mix Ultra Out",
        ] {
            assert_eq!(mix_ultra_port(&MidiPorts(&[Ok(name)])), Some(0), "{name}");
        }
        for name in [
            "Hercules DJControl Mix",
            "DJControl Inpulse 300",
            "DJControl Mix Ultrasonic",
            "DJControl Mix Ultra MK2",
            "Through 32:0",
        ] {
            assert_eq!(mix_ultra_port(&MidiPorts(&[Ok(name)])), None, "{name}");
        }
    }
}
