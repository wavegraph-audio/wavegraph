//! Exercise native discovery and callbacks without a physical controller.
#![cfg(all(target_os = "macos", feature = "midir"))]

use core::{error::Error, time::Duration};
use midir::{MidiOutput, os::unix::VirtualOutput};
use std::{io, sync::mpsc, thread, time::Instant};
use wavegraph_controller::{
    Mapping,
    host::{ControllerInput, PortChange},
};

#[test]
#[ignore = "creates system MIDI ports; disconnect physical controllers first"]
fn connect_unplug_and_reconnect() -> Result<(), Box<dyn Error>> {
    const TIMEOUT: Duration = Duration::from_secs(4);
    let mut input = ControllerInput::new("WaveGraph hotplug test")?;
    let (send, receive) = mpsc::channel();
    let mut next_change = || -> io::Result<PortChange> {
        let start = Instant::now();
        while start.elapsed() < TIMEOUT {
            let send = send.clone();
            if let Some(change) = input.poll(move |mapping, _, bytes| {
                let _ = send.send((mapping, bytes.to_vec()));
            })? {
                return Ok(change);
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(io::Error::other(
            "timed out waiting for a CoreMIDI port change",
        ))
    };

    for name in ["DJControl Mix Ultra", "DDJ-200_2"] {
        let model = format!("{name} Port {}", std::process::id());
        let mut port = MidiOutput::new("WaveGraph virtual controller")?.create_virtual(&model)?;
        assert_eq!(next_change()?, PortChange::Connected(model.clone()));
        for message in [[0x91, 7, 127], [0x91, 7, 0], [0xb2, 9, 127], [0xb0, 99, 17]] {
            port.send(&message)?;
            let (mapping, bytes) = receive.recv_timeout(TIMEOUT)?;
            assert_eq!(Some(mapping), Mapping::from_ble_name(name.as_bytes()));
            assert_eq!(bytes, message);
        }
        drop(port);
        assert_eq!(next_change()?, PortChange::Disconnected(model.clone()));
    }
    Ok(())
}
