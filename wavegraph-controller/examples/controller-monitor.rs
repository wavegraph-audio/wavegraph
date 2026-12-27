//! Monitor any supported controller over a system MIDI input.

use core::{error::Error, time::Duration};
use std::{
    sync::mpsc::{self, RecvTimeoutError},
    time::Instant,
};
use wavegraph_controller::host::ControllerInput;

const SCAN_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) fn main() -> Result<(), Box<dyn Error>> {
    let mut input = ControllerInput::new("WaveGraph MIDI monitor")?;
    let (tx, rx) = mpsc::channel();
    let mut last_ports = None;
    println!("Waiting for one supported MIDI controller. Ctrl-C to exit.");
    loop {
        let tx = tx.clone();
        match input.poll(move |mapping, timestamp, bytes| {
            // Keep terminal I/O off the system MIDI callback.
            let _ = tx.send((mapping, timestamp, bytes.to_vec()));
        }) {
            Ok(Some(change)) => println!("{change}"),
            Err(error) => eprintln!("Could not open MIDI input: {error}"),
            Ok(None) => {}
        }
        if input.is_connected() {
            last_ports = None;
        } else {
            let mut names: Vec<_> = input.port_names().collect();
            names.sort_unstable();
            if last_ports.as_ref() != Some(&names) {
                if names.is_empty() {
                    println!("No MIDI inputs visible.");
                } else {
                    println!("Available MIDI inputs: {}", names.join(", "));
                }
                last_ports = Some(names);
            }
        }
        let scanned = Instant::now();
        while scanned.elapsed() < SCAN_INTERVAL {
            match rx.recv_timeout(SCAN_INTERVAL.saturating_sub(scanned.elapsed())) {
                Ok((mapping, time, bytes)) => {
                    println!("{time:>12} µs  {}", mapping.message(&bytes))
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}
