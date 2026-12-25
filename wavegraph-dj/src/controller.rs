//! Connect the Mix Ultra's MIDI input and transport LEDs to the decks.

use crate::audio::DeckPosition;
use alloc::sync::Arc;
use async_channel::{Receiver, Sender};
use core::{
    fmt,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use midir::{InitError, MidiOutput, MidiOutputConnection, MidiOutputPort, PortInfoError};
use std::{io, thread, time::Instant};
use wavegraph_controller::{
    Control, Deck, Jog,
    host::{MixUltraInput, PortChange, scan_mix_ultra_ports},
    mix_ultra,
};

pub(crate) const LOG_TARGET: &str = module_path!();
const CLIENT: &str = "WaveGraph DJ";
const SCAN_INTERVAL: Duration = Duration::from_millis(250);
const FEEDBACK_INTERVAL: Duration = Duration::from_millis(25);
const FIRST_PACKET_TIMEOUT: Duration = Duration::from_secs(5);
const SENSING_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(2);

pub(crate) struct Event {
    control: Control,
    session: u64,
    packet: Option<u64>,
    received: Instant,
}

impl Event {
    pub(crate) fn dispatch(self, pending: usize, delayed: &mut bool) -> Control {
        let age = self.received.elapsed();
        if age >= SCAN_INTERVAL && !*delayed {
            tracing::info!(session = self.session, packet = self.packet, control = ?self.control, pending,
                queue_ms = age.as_millis(), "MIDI controls waiting on the UI");
        }
        *delayed = age >= SCAN_INTERVAL;
        tracing::debug!(session = self.session, packet = self.packet, control = ?self.control, pending,
            queue_us = age.as_micros(), "dispatching MIDI control");
        self.control
    }
}

pub(crate) fn listen(
    feedback: impl Fn() -> [DeckPosition; 2] + Send + 'static,
    reconnect: Arc<AtomicBool>,
) -> io::Result<Receiver<Event>> {
    let (send, receive) = async_channel::unbounded();
    thread::Builder::new()
        .name("wavegraph-dj MIDI".into())
        .spawn(move || run(&send, feedback, &reconnect))?;
    Ok(receive)
}

// Keep a failed backend out of service until its next attempt. A successful
// scan resets the backoff. Input and LED output each own one of these.
struct Endpoint<T> {
    client: Option<T>,
    retry_at: Option<Instant>,
    delay: Duration,
}

impl<T> Default for Endpoint<T> {
    fn default() -> Self {
        Self {
            client: None,
            retry_at: None,
            delay: SCAN_INTERVAL,
        }
    }
}

impl<T> Endpoint<T> {
    fn poll(
        &mut self,
        direction: &str,
        open: impl FnOnce() -> Result<T, InitError>,
        scan: impl FnOnce(&mut T) -> io::Result<()>,
    ) {
        if self.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let client = match &mut self.client {
            Some(client) => client,
            None => {
                tracing::debug!(direction, "initializing system MIDI client");
                match open() {
                    Ok(client) => {
                        tracing::info!(direction, "initialized MIDI discovery client");
                        self.client.insert(client)
                    }
                    Err(error) => {
                        self.failed(direction, "initialize", error);
                        return;
                    }
                }
            }
        };
        match scan(client) {
            Ok(()) => {
                self.retry_at = None;
                self.delay = SCAN_INTERVAL;
            }
            Err(error) => self.failed(direction, "scan or connect", error),
        }
    }

    fn failed(&mut self, direction: &str, operation: &str, error: impl fmt::Display) {
        tracing::error!(direction, operation, %error, retry_ms = self.delay.as_millis(),
            "MIDI failure, reopening with a fresh client");
        self.client = None;
        self.retry_at = Instant::now().checked_add(self.delay);
        self.delay = self.delay.saturating_mul(2).min(MAX_RETRY);
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Port {
    id: String,
    name: Result<String, PortInfoError>,
    matched: bool,
}

impl Port {
    fn new(id: String, name: Result<&str, PortInfoError>, matched: bool) -> Self {
        Self {
            id,
            name: name.map(str::to_owned),
            matched,
        }
    }
}

#[derive(Default)]
struct Ports(Option<Vec<Port>>);

impl Ports {
    fn report(&mut self, direction: &str, mut ports: Vec<Port>) -> io::Result<()> {
        ports.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        let matches = ports.iter().filter(|p| p.matched).count();
        let unreadable = ports.iter().any(|p| p.name.is_err());
        if self.0.as_ref() != Some(&ports) {
            tracing::info!(direction, matches, ?ports, "system MIDI ports changed");
            for port in &ports {
                if let Err(error) = port.name {
                    tracing::error!(direction, id = %port.id, %error, "could not read MIDI port name");
                }
            }
            if matches > 1 {
                tracing::info!(
                    direction,
                    matches,
                    "multiple Mix Ultra endpoints, waiting for a single match"
                );
            }
            self.0 = Some(ports);
        }
        if matches == 0 && unreadable {
            return Err(io::Error::other(
                "no matching MIDI port and an endpoint name was unreadable",
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Activity {
    packets: AtomicU64,
    sensing: AtomicBool,
}

#[derive(Default)]
struct InputMonitor {
    ports: Ports,
    session: u64,
    activity: Arc<Activity>,
    last_packet: u64,
    waiting_since: Option<Instant>,
    retried_silence: bool,
}

impl InputMonitor {
    fn scan(&mut self, input: &mut MixUltraInput, events: &Sender<Event>) -> io::Result<()> {
        let opening = Instant::now();
        let mut ports = Vec::new();
        let change = input.poll_with_ports(
            |port, name| {
                self.session = self.session.wrapping_add(1);
                self.last_packet = 0;
                self.activity = Arc::default();
                tracing::debug!(session = self.session, %name, id = %port.id(), "opening Mix Ultra MIDI input");
                let mut buttons =
                    Input::new(events.clone(), self.session, opening, self.activity.clone());
                move |time, bytes: &[u8]| buttons.receive(time, bytes)
            },
            |port, name, matched| ports.push(Port::new(port.id(), name, matched)),
        );
        self.ports.report("input", ports)?;
        match change? {
            Some(PortChange::Connected(port)) => {
                self.waiting_since = Some(opening);
                tracing::info!(session = self.session, %port, open_ms = opening.elapsed().as_millis(),
                    "opened Mix Ultra MIDI input");
            }
            Some(PortChange::Disconnected(port)) => {
                tracing::info!(session = self.session, %port, "disconnected Mix Ultra MIDI input");
            }
            None => {}
        }
        if !input.is_connected() {
            self.waiting_since = None;
            self.retried_silence = false;
        }
        Ok(())
    }

    fn retry_silent_input(&mut self, now: Instant) -> bool {
        let packets = self.activity.packets.load(Ordering::Relaxed);
        if packets != self.last_packet {
            self.last_packet = packets;
            self.waiting_since = Some(now);
            return false;
        }
        let Some(opened) = self.waiting_since else {
            return false;
        };
        let elapsed = now.saturating_duration_since(opened);
        if packets != 0 {
            if self.activity.sensing.load(Ordering::Relaxed) && elapsed >= SENSING_TIMEOUT {
                tracing::error!(
                    session = self.session,
                    packets,
                    silence_ms = elapsed.as_millis(),
                    "Mix Ultra Active Sensing traffic stopped, reopening MIDI input"
                );
                return true;
            }
            return false;
        }
        if elapsed < FIRST_PACKET_TIMEOUT {
            return false;
        }
        self.waiting_since = None;
        let retry = !self.retried_silence;
        self.retried_silence = true;
        tracing::info!(
            session = self.session,
            elapsed_ms = elapsed.as_millis(),
            reopening = retry,
            "open Mix Ultra input has received no MIDI packets"
        );
        retry
    }
}

fn run(events: &Sender<Event>, feedback: impl Fn() -> [DeckPosition; 2], reconnect: &AtomicBool) {
    let mut input = Endpoint::default();
    let mut output = Endpoint::default();
    let mut monitor = InputMonitor::default();
    let mut output_ports = Ports::default();
    tracing::info!("MIDI worker started, watching for Mix Ultra");
    while !events.is_closed() {
        let started = Instant::now();
        if reconnect.swap(false, Ordering::Relaxed) {
            tracing::info!("reopening MIDI input and output at user request");
            input = Endpoint::default();
            output = Endpoint::default();
            monitor.waiting_since = None;
            monitor.retried_silence = false;
        }
        let was_connected = input
            .client
            .as_ref()
            .is_some_and(MixUltraInput::is_connected);
        input.poll(
            "input",
            || MixUltraInput::new(CLIENT),
            |input| monitor.scan(input, events),
        );
        let connected = input
            .client
            .as_ref()
            .is_some_and(MixUltraInput::is_connected);
        let reopen = (connected && monitor.retry_silent_input(Instant::now()))
            || (was_connected && !connected && input.client.is_some());
        if reopen {
            input = Endpoint::default();
        }
        if !connected {
            monitor.waiting_since = None;
        }
        // An output-only device is visible in the inventory. Enable feedback
        // once its input is connected and the output is also unambiguous.
        output.poll("output", Output::new, |output| {
            output.scan(&mut output_ports, connected && !reopen)?;
            if let Some(lights) = &mut output.lights {
                lights.update(feedback())?;
            }
            Ok(())
        });
        if started.elapsed() >= SCAN_INTERVAL {
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis(),
                "slow MIDI discovery scan"
            );
        }
        if reopen {
            continue;
        }
        while let Some(lights) = output.client.as_mut().and_then(|o| o.lights.as_mut()) {
            if SCAN_INTERVAL.saturating_sub(started.elapsed()) <= FEEDBACK_INTERVAL {
                break;
            }
            thread::sleep(FEEDBACK_INTERVAL);
            if events.is_closed() || reconnect.load(Ordering::Relaxed) {
                break;
            }
            if let Err(error) = lights.update(feedback()) {
                output.failed("output", "send LED feedback", error);
                break;
            }
        }
        thread::sleep(SCAN_INTERVAL.saturating_sub(started.elapsed()));
    }
    tracing::info!("MIDI worker stopped");
}

struct Input {
    events: Sender<Event>,
    session: u64,
    packet: u64,
    opening: Instant,
    activity: Arc<Activity>,
    last_sense: Option<Instant>,
    mapped: bool,
    cue: [bool; 2],
    touch: [bool; 2],
}

impl Input {
    fn new(events: Sender<Event>, session: u64, opening: Instant, activity: Arc<Activity>) -> Self {
        Self {
            events,
            session,
            packet: 0,
            opening,
            activity,
            last_sense: None,
            mapped: false,
            cue: [false; 2],
            touch: [false; 2],
        }
    }

    fn receive(&mut self, midi_us: u64, bytes: &[u8]) {
        let received = Instant::now();
        self.packet = self.packet.wrapping_add(1);
        self.activity.packets.store(self.packet, Ordering::Relaxed);
        // Arm only after observing a repeating Active Sensing stream. Once
        // armed, any MIDI traffic proves the input is still alive.
        if bytes == [0xfe]
            && !self.activity.sensing.load(Ordering::Relaxed)
            && self
                .last_sense
                .replace(received)
                .is_some_and(|last| received.duration_since(last) < SENSING_TIMEOUT)
        {
            self.activity.sensing.store(true, Ordering::Relaxed);
            tracing::info!(
                session = self.session,
                "Mix Ultra MIDI Active Sensing established"
            );
        }
        if self.packet == 1 {
            tracing::info!(
                session = self.session,
                midi_us,
                elapsed_ms = self.opening.elapsed().as_millis(),
                "received first Mix Ultra MIDI packet"
            );
        }
        // Desktop keeps both Play layers bound to the transport toggle
        // and triggers hot cues on press only. Keep unused pad releases
        // and channel knob traffic out of the UI queue.
        let control = match mix_ultra::decode(bytes) {
            Some(Control::Stutter(deck)) => Some(Control::PlayPause(deck)),
            Some(
                Control::HotCueRelease { .. }
                | Control::Filter(..)
                | Control::Eq(..)
                | Control::Fx(_),
            ) => None,
            other => other,
        };
        if let Some(control) = control {
            match control {
                Control::Cue(deck, down) => self.cue[deck.index()] = down,
                Control::Jog {
                    deck,
                    gesture: Jog::Touch(down),
                    ..
                } => self.touch[deck.index()] = down,
                _ => {}
            }
            self.send(control, Some(self.packet), received);
            if !self.mapped {
                self.mapped = true;
                tracing::info!(
                    session = self.session,
                    packet = self.packet,
                    ?control,
                    elapsed_ms = self.opening.elapsed().as_millis(),
                    "received first mapped Mix Ultra control"
                );
            }
        }
        tracing::debug!(session = self.session, packet = self.packet, midi_us,
            mapped = control.is_some(), midi = %mix_ultra::Message(bytes), "MIDI RX");
    }

    fn send(&self, control: Control, packet: Option<u64>, received: Instant) {
        if self
            .events
            .try_send(Event {
                control,
                session: self.session,
                packet,
                received,
            })
            .is_err()
        {
            tracing::error!(
                session = self.session,
                ?packet,
                ?control,
                "could not deliver MIDI control to UI"
            );
        }
    }

    fn release(&self, control: Control) {
        tracing::info!(
            session = self.session,
            ?control,
            "releasing held control as MIDI input closes"
        );
        self.send(control, None, Instant::now());
    }
}

// The connection owns its callback and releases its held buttons in packet order.
impl Drop for Input {
    fn drop(&mut self) {
        for deck in [Deck::A, Deck::B] {
            if self.cue[deck.index()] {
                self.release(Control::Cue(deck, false));
            }
            if self.touch[deck.index()] {
                self.release(Control::Jog {
                    deck,
                    shifted: false,
                    gesture: Jog::Touch(false),
                });
            }
        }
    }
}

struct Output {
    discovery: MidiOutput,
    lights: Option<Lights>,
}

impl Output {
    fn new() -> Result<Self, InitError> {
        Ok(Self {
            discovery: MidiOutput::new(CLIENT)?,
            lights: None,
        })
    }

    fn scan(&mut self, inventory: &mut Ports, input_connected: bool) -> io::Result<()> {
        let mut ports = Vec::new();
        let found = scan_mix_ultra_ports(&self.discovery, |port, name, matched| {
            ports.push(Port::new(port.id(), name, matched));
        });
        inventory.report("output", ports)?;
        let found = found.filter(|_| input_connected);
        if self.lights.as_ref().map(|l| &l.port) != found.as_ref().map(|p| &p.0) {
            self.lights = None;
            if let Some((port, name)) = found {
                self.lights = Some(Lights::open(port, name)?);
            }
        }
        Ok(())
    }
}

struct Lights {
    port: MidiOutputPort,
    name: String,
    connection: MidiOutputConnection,
    last: Option<[DeckPosition; 2]>,
}

impl Lights {
    fn open(port: MidiOutputPort, name: String) -> io::Result<Self> {
        tracing::debug!(%name, id = %port.id(), "opening Mix Ultra LED output");
        let connection = MidiOutput::new(CLIENT)
            .map_err(io::Error::other)?
            .connect(&port, "Deck lights")
            .map_err(|error| {
                io::Error::other(format!("connecting output {name} ({}): {error}", port.id()))
            })?;
        tracing::info!(%name, id = %port.id(), "opened Mix Ultra LED output");
        Ok(Self {
            port,
            name,
            connection,
            last: None,
        })
    }

    fn send(&mut self, deck: Deck, light: &str, bytes: [u8; 3]) -> io::Result<()> {
        self.connection.send(&bytes).map_err(|error| {
            io::Error::other(format!(
                "sending {deck:?} {light} {bytes:02X?} to {} ({}): {error}",
                self.name,
                self.port.id()
            ))
        })?;
        tracing::debug!(
            ?deck,
            light,
            bytes = format_args!("{bytes:02X?}"),
            "MIDI TX"
        );
        Ok(())
    }

    fn update(&mut self, states: [DeckPosition; 2]) -> io::Result<()> {
        for deck in [Deck::A, Deck::B] {
            let i = deck.index();
            let state = states[i];
            if self
                .last
                .is_none_or(|last| last[i].playing != state.playing)
            {
                self.send(deck, "Play", mix_ultra::play_led(deck, state.playing))?;
            }
            if self
                .last
                .is_none_or(|last| last[i].at_cue() != state.at_cue())
            {
                self.send(deck, "Cue", mix_ultra::cue_led(deck, state.at_cue()))?;
            }
            let changed = self
                .last
                .map_or(u8::MAX, |last| last[i].hot_cues ^ state.hot_cues);
            for slot in 0..8 {
                let bit = 1 << slot;
                if changed & bit != 0 {
                    self.send(
                        deck,
                        "Hot Cue",
                        mix_ultra::hot_cue_led(deck, slot, state.hot_cues & bit != 0)
                            .expect("valid pad"),
                    )?;
                }
            }
        }
        if self.last.is_none() {
            tracing::info!(port = %self.name, "sent initial Mix Ultra LED state");
        }
        self.last = Some(states);
        Ok(())
    }
}

impl Drop for Lights {
    fn drop(&mut self) {
        tracing::info!(port = %self.name, "closing Mix Ultra LED output");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Pitch;

    #[test]
    fn desktop_retains_shift_play_and_press_only_hot_cues() {
        let (events, receive) = async_channel::unbounded();
        let mut input = Input::new(events, 3, Instant::now(), Arc::default());
        for packet in [
            [0x94, 7, 127],
            [0x97, 4, 127],
            [0x87, 12, 64],
            [0xb1, 1, 63],
            [0xb2, 4, 64],
        ] {
            input.receive(17, &packet);
        }
        assert_eq!(
            receive.try_recv().map(|e| e.control),
            Ok(Control::PlayPause(Deck::A))
        );
        assert_eq!(
            receive.try_recv().map(|e| e.control),
            Ok(Control::HotCue {
                deck: Deck::B,
                slot: 4,
                clear: false
            })
        );
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn mix_ultra_tempo_faders_follow_the_panel_markings() {
        for (deck, status) in [(Deck::A, 0xb1), (Deck::B, 0xb2)] {
            // CC 8 decreases toward + Tempo. The center detent is exactly unity.
            for (cc, basis_points) in [(0, 800), (63, 13), (64, 0), (65, -13), (127, -800)] {
                let tempo = match mix_ultra::decode(&[status, 8, cc]) {
                    Some(Control::Tempo(target, value)) => {
                        Some((target, Pitch::from_midi(value).basis_points()))
                    }
                    _ => None,
                };
                assert_eq!(tempo, Some((deck, basis_points)), "CC 8 value {cc}");
            }
        }
    }

    #[test]
    fn unplug_releases_only_buttons_still_held() {
        let (events, receive) = async_channel::unbounded();
        let mut input = Input::new(events, 3, Instant::now(), Arc::default());
        for packet in [[0x91, 6, 127], [0x92, 8, 127], [0x91, 8, 127], [0x81, 8, 0]] {
            input.receive(17, &packet);
            assert_eq!(
                receive.try_recv().ok().map(|e| e.control),
                mix_ultra::decode(&packet)
            );
        }
        drop(input);
        assert_eq!(
            receive.try_recv().map(|e| e.control),
            Ok(Control::Cue(Deck::A, false))
        );
        assert_eq!(
            receive.try_recv().map(|e| e.control),
            Ok(Control::Jog {
                deck: Deck::B,
                shifted: false,
                gesture: Jog::Touch(false)
            })
        );
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn silent_open_retries_once() {
        let opened = Instant::now();
        let deadline = opened
            .checked_add(FIRST_PACKET_TIMEOUT)
            .expect("short interval");
        let mut monitor = InputMonitor {
            waiting_since: Some(opened),
            ..Default::default()
        };
        assert!(!monitor.retry_silent_input(opened));
        assert!(monitor.retry_silent_input(deadline));
        monitor.waiting_since = Some(opened);
        assert!(!monitor.retry_silent_input(deadline));
    }

    #[test]
    fn idle_input_is_healthy_until_active_sensing_has_been_established() {
        let opened = Instant::now();
        let mut monitor = InputMonitor {
            waiting_since: Some(opened),
            ..Default::default()
        };
        let (send, receive) = async_channel::unbounded();
        let mut input = Input::new(send, 1, opened, monitor.activity.clone());
        input.receive(1000, &[0xfe]);
        assert!(!monitor.retry_silent_input(opened));
        let deadline = opened
            .checked_add(FIRST_PACKET_TIMEOUT)
            .expect("idle interval");
        assert!(!monitor.retry_silent_input(deadline));
        assert!(receive.try_recv().is_err());
        input.receive(1001, &[0x92, 7, 127]);
        let event = receive.try_recv().expect("mapped packet");
        assert_eq!(
            (event.session, event.packet, event.control),
            (1, Some(2), Control::PlayPause(Deck::B))
        );
        input.receive(1002, &[0xfe]);
        assert!(!monitor.retry_silent_input(deadline));
        let timeout = deadline
            .checked_add(SENSING_TIMEOUT)
            .expect("sensing interval");
        input.receive(1003, &[0xf8]);
        assert!(!monitor.retry_silent_input(timeout));
        assert!(
            monitor.retry_silent_input(
                timeout
                    .checked_add(SENSING_TIMEOUT)
                    .expect("sensing interval")
            )
        );
    }

    #[test]
    fn failed_backend_is_discarded_and_reinitialized_after_backoff() {
        let mut endpoint = Endpoint::default();
        endpoint.poll("input", || Err(InitError), |_: &mut u8| unreachable!());
        assert!(endpoint.client.is_none());
        endpoint.retry_at = Instant::now().checked_add(MAX_RETRY);
        endpoint.poll("input", || unreachable!(), |_| unreachable!());
        for _ in 0..5 {
            endpoint.retry_at = None;
            endpoint.poll("input", || Ok(1), |_| Err(io::Error::other("disconnected")));
            assert!(endpoint.client.is_none());
        }
        assert_eq!(endpoint.delay, MAX_RETRY);
        endpoint.retry_at = None;
        endpoint.poll("input", || Ok(2), |_| Ok(()));
        assert_eq!(endpoint.client, Some(2));
        assert_eq!(endpoint.delay, SCAN_INTERVAL);
        assert!(endpoint.retry_at.is_none());
    }
}
