//! Pair with a DJ controller on CPU0. The WL82 interrupts run the
//! BLE protocol. Only the foreground service chooses a peer and moves MIDI.
#![cfg_attr(
    not(target_os = "none"),
    allow(dead_code, reason = "The host preview has no WL82 radio.")
)]

use core::mem::ManuallyDrop;
use fm1::{bluetooth::BluetoothPort, time::Timers};
use fm1_bluetooth::{BluetoothExt, Failure, Link, MidiCentral, Pairing, ReceiveError, StartError};
use wavegraph_controller::Mapping;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum LinkState {
    #[default]
    Off,
    Scanning,
    Connecting,
    Discovering,
    Ready(bool),
    PairFailed(u8),
    Passkey(u32),
    Reset,
    Failed(StartError),
}

/// AES activity reported by the BSP, including pairing and key setup.
#[cfg(feature = "browser")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum PacketAes {
    #[default]
    Unknown,
    Hardware,
    Fault,
}

/// One legacy advertising field has at most 29 name bytes after its
/// length and type. Keep the spelling and spacing of the matching report.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PeerName([u8; 29]);

impl PeerName {
    pub(crate) fn from_report(name: &[u8]) -> Self {
        // The LCD font is ASCII. Discard control bytes and padding before
        // using the name as part of a bounded, single-line label.
        let mut bytes = [b' '; 29];
        for (out, byte) in bytes
            .iter_mut()
            .zip(name.iter().filter(|b| b.is_ascii_graphic() || **b == b' '))
        {
            *out = *byte;
        }
        Self(bytes)
    }

    pub(crate) fn label(&self) -> &str {
        core::str::from_utf8(&self.0)
            .expect("ASCII")
            .trim_matches([' ', '\0'])
    }
}

// A scan response may advertise the name separately from the service.
// Keep the chosen mapping with the peer. GATT checks the MIDI service.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Peer {
    pub name: PeerName,
    pub mapping: &'static Mapping,
}

impl Peer {
    /// The host preview and packet fixtures replay this model's MIDI addresses.
    #[cfg(any(not(target_os = "none"), test))]
    pub(crate) fn mix_ultra() -> Self {
        Self::from_report(b"DJControl Mix Ultra").expect("Mix Ultra fixture")
    }

    pub(crate) fn from_report(name: &[u8]) -> Option<Self> {
        Some(Self {
            mapping: Mapping::from_ble_name(name)?,
            name: PeerName::from_report(name),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Search {
    #[default]
    Listening,
    Confirm {
        address: fm1_bluetooth::Peer,
        mapping: &'static Mapping,
        start: u32,
    },
    // Remember an accepted attempt until scanning resumes, even if the
    // entire connection starts and ends between two foreground polls.
    Attempt(u32),
    Cooldown(u32),
    Paused(u8),
}

impl Search {
    // The BSP combines shortened and complete local names. When one
    // model's name could be a prefix of another, allow half a second
    // for a full name to arrive. Only connect from a fresh report.
    fn candidate(&mut self, address: fm1_bluetooth::Peer, name: &[u8], now: u32) -> Option<Peer> {
        if !matches!(self, Self::Listening | Self::Confirm { .. }) {
            return None;
        }
        let peer = Peer::from_report(name)?;
        if !peer.mapping.wait_for_full_name() {
            *self = Self::Listening;
            return Some(peer);
        }

        // Interleaved advertisements must neither confirm another
        // controller nor restart its wait. Expire a stale match at 2 s.
        if let Self::Confirm {
            address: first,
            mapping,
            start,
        } = *self
            && now.wrapping_sub(start) < 2 * Timers::TICK_HZ
        {
            if first != address {
                return None;
            }
            if mapping == peer.mapping {
                return (now.wrapping_sub(start) >= Timers::TICK_HZ / 2).then_some(peer);
            }
        }
        *self = Self::Confirm {
            address,
            mapping: peer.mapping,
            start: now,
        };
        None
    }

    // Only time out initiation. Discovery, pairing, and an established link
    // have their own protocol timers. The 100 Hz counter wraps at 2^32.
    fn timed_out(self, now: u32) -> bool {
        matches!(self, Self::Attempt(start) if now.wrapping_sub(start) >= 3 * Timers::TICK_HZ)
    }

    fn scan(&mut self, now: u32, failure: Option<Failure>, retry: bool) {
        // The stack retains the last failure until a new attempt. Inspect
        // it once on return to scanning so a retry cannot rearm the pause.
        *self = match *self {
            Self::Attempt(_) => match failure {
                Some(Failure::Pairing(code) | Failure::PairingDisconnected(code)) => {
                    Self::Paused(code)
                }
                Some(Failure::PairingRequired) => Self::Paused(0),
                _ => Self::Cooldown(now),
            },
            Self::Paused(_) if retry => Self::Cooldown(now),
            Self::Cooldown(start) if now.wrapping_sub(start) >= Timers::TICK_HZ => Self::Listening,
            state => state,
        };
    }
}

// The BSP's Cpu0 wrapper accepts the raw foreground handle, which the
// MIDI stack keeps private. Apply the same checks to the owned endpoint.
struct Cpu0Central(ManuallyDrop<MidiCentral>);

// SAFETY: RTICX moves this unique handle from init to one CPU0 task. It
// stays private, has no shared accessor, and checks the core before use
// and destruction. The BSP serializes each operation with both BLE IRQs.
unsafe impl Send for Cpu0Central {}

impl Cpu0Central {
    fn get(&mut self) -> &mut MidiCentral {
        assert_eq!(fm1::identity::core_id(), Some(0));
        &mut self.0
    }
}

impl Drop for Cpu0Central {
    fn drop(&mut self) {
        assert_eq!(fm1::identity::core_id(), Some(0));
        // SAFETY: The endpoint is still initialized and owned exclusively
        // here. ManuallyDrop keeps its radio shutdown off any other core.
        unsafe { ManuallyDrop::drop(&mut self.0) };
    }
}

pub(crate) struct Radio {
    central: Result<Cpu0Central, LinkState>,
    search: Search,
    pub(crate) peer: Option<Peer>,
}

impl Radio {
    /// Call in CPU0 init before starting audio. The BSP reserves the radio
    /// until reset even on failure. The decks can still play locally.
    pub(crate) fn new(port: BluetoothPort) -> Self {
        let central = port
            .start_midi_central(Pairing::Proactive)
            .map(|central| Cpu0Central(ManuallyDrop::new(central)))
            .map_err(|error| match error {
                StartError::StopFailed => LinkState::Reset,
                _ => LinkState::Failed(error),
            });
        Self {
            central,
            search: Search::default(),
            peer: None,
        }
    }

    /// Drop the foreground endpoint on CPU0 outside the panel lock. The
    /// BSP masks the radio IRQs and stops the current scan or connection.
    /// Its port stays reserved until boot, so this choice lasts until reset.
    pub(crate) fn stop(&mut self) {
        if self.central.is_ok() {
            self.central = Err(LinkState::Off);
        }
    }

    /// Poll outside RTICX locks. Starting or cancelling an attempt can wait
    /// for a 40 ms radio window. Only a fresh ENV press should set retry.
    pub(crate) fn poll(&mut self, now: u32, retry: bool) -> LinkState {
        let central = match &mut self.central {
            Ok(endpoint) => endpoint.get(),
            Err(state) => return *state,
        };

        let mut link = central.link();
        if link == Link::Connecting && self.search.timed_out(now) {
            central.cancel();
            link = central.link();
        }

        match link {
            Link::Scanning => {
                self.peer = None;
                self.search.scan(now, central.failure(), retry);
                // Drain during the pause and one-second backoff too. Use
                // a fresh address on each attempt and cap work at one
                // scan ring (16 reports) even if interrupts refill it.
                for _ in 0..16 {
                    let Some(report) = central.try_scan() else {
                        break;
                    };
                    if let Some(peer) = self.search.candidate(report.peer, &report.name, now) {
                        if central.connect(report.peer) {
                            self.peer = Some(peer);
                            self.search = Search::Attempt(now);
                            return LinkState::Connecting;
                        }
                        if central.link() == Link::StopFailed {
                            return LinkState::Reset;
                        }
                        break;
                    }
                }
                match self.search {
                    Search::Paused(code) => LinkState::PairFailed(code),
                    _ => LinkState::Scanning,
                }
            }
            Link::Connecting => LinkState::Connecting,
            Link::Connected | Link::Ready => match central.passkey() {
                Some(key) => LinkState::Passkey(key),
                None if link == Link::Ready => LinkState::Ready(central.midi().encrypted()),
                None => LinkState::Discovering,
            },
            Link::StopFailed => LinkState::Reset,
            Link::Advertising => LinkState::Reset,
        }
    }

    /// Query only while viewing diagnostics, outside the panel lock.
    #[cfg(feature = "browser")]
    pub(crate) fn packet_aes(&mut self) -> PacketAes {
        let Ok(central) = &mut self.central else {
            return PacketAes::Unknown;
        };
        match central.get().midi().aes_status() {
            Some((_, Some(_))) => PacketAes::Fault,
            None | Some((0, None)) => PacketAes::Unknown,
            Some((_, None)) => PacketAes::Hardware,
        }
    }

    /// Preserve the stack's gap notification before any subsequent packet.
    pub(crate) fn receive(&mut self) -> Result<Option<fm1_bluetooth::Received>, ReceiveError> {
        let Ok(central) = &mut self.central else {
            return Ok(None);
        };
        central.get().midi().try_receive()
    }

    pub(crate) fn send(&mut self, packet: [u8; 4], now: u32) -> bool {
        // BLE MIDI takes the low 13 bits of a millisecond clock. The
        // product wraps at 2^32, a multiple of that wire timestamp period.
        let ms = now.wrapping_mul(1_000 / Timers::TICK_HZ);
        self.central
            .as_mut()
            .is_ok_and(|central| central.get().midi().try_send(packet, ms).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_whole_advertised_name_with_or_without_vendor() {
        let ultra = Peer::from_report(b"DJControl Mix Ultra").expect("Ultra");
        let mix = Peer::from_report(b"DJControl Mix").expect("Mix");
        assert_ne!(mix.mapping, ultra.mapping);
        assert_eq!(
            Peer::from_report(b"HERCULES DJControl-Mix_Ultra").map(|p| p.mapping),
            Some(ultra.mapping)
        );
        assert_eq!(
            Peer::from_report(b"Hercules DJControl Mix").map(|p| p.mapping),
            Some(mix.mapping)
        );
        assert!(Peer::from_report(b"DJControl Mix 2").is_none());
        assert!(Peer::from_report(b"DJControl Mix Ultrasonic").is_none());
        assert!(Peer::from_report(b"DJControl Mix Ultra 2").is_none());
        assert!(Peer::from_report(b"").is_none());
    }

    #[test]
    fn numbered_units_keep_the_advertised_name_and_base_mapping() {
        for (base, name, label) in [
            ("DDJ-200", "ddj-200_1", "ddj-200_1"),
            ("DDJ-FLX2", "DDJ-FLX2_16\0", "DDJ-FLX2_16"),
        ] {
            let peer = Peer::from_report(name.as_bytes()).expect("numbered unit");
            assert_eq!(peer.name.label(), label);
            assert_eq!(Some(peer.mapping), Mapping::from_ble_name(base.as_bytes()));
        }
        for name in [
            "DDJ-200_0",
            "DDJ-200_01",
            "DDJ-FLX2_17",
            "DDJ-2000",
            "DDJ-200 MK2",
        ] {
            assert!(Peer::from_report(name.as_bytes()).is_none(), "{name}");
        }
    }

    #[test]
    fn a_short_name_needs_a_repeat_unless_the_full_name_arrives() {
        let a = fm1_bluetooth::Peer {
            address: [1; 6],
            random: true,
        };
        let b = fm1_bluetooth::Peer {
            address: [2; 6],
            random: true,
        };
        let mix = b"DJControl Mix";
        let ultra = b"DJControl Mix Ultra";
        let mut search = Search::Listening;
        assert!(search.candidate(a, mix, 10).is_none());
        assert!(search.candidate(a, mix, 11).is_none());
        let peer = search.candidate(a, ultra, 12).expect("full name");
        assert_eq!(Some(peer.mapping), Mapping::from_ble_name(ultra));

        assert!(search.candidate(b, mix, u32::MAX - 24).is_none());
        assert!(search.candidate(b, mix, 24).is_none());
        assert!(search.candidate(a, mix, 25).is_none());
        let peer = search
            .candidate(b, mix, 25)
            .expect("same address after 500 ms");
        assert_eq!(Some(peer.mapping), Mapping::from_ble_name(mix));

        // The first candidate disappears. A different unit gets a new wait.
        assert!(search.candidate(a, mix, 175).is_none());
        assert!(search.candidate(a, mix, 224).is_none());
        assert!(search.candidate(a, mix, 225).is_some());
        for mut blocked in [Search::Cooldown(0), Search::Paused(1)] {
            assert!(blocked.candidate(a, mix, 1).is_none());
            assert!(blocked.candidate(a, ultra, 60).is_none());
        }
    }

    #[test]
    fn initiation_times_out_after_three_seconds_across_tick_wrap() {
        let search = Search::Attempt(u32::MAX - 149);
        assert!(!search.timed_out(149));
        assert!(search.timed_out(150));
    }

    #[test]
    fn ordinary_disconnect_waits_one_second_across_tick_wrap() {
        let mut search = Search::Attempt(u32::MAX - 349);
        search.scan(u32::MAX - 49, Some(Failure::Disconnected(8)), false);
        search.scan(49, None, false);
        assert_eq!(search, Search::Cooldown(u32::MAX - 49));
        search.scan(50, None, false);
        assert_eq!(search, Search::Listening);
    }

    #[test]
    fn pairing_waits_for_a_new_press_and_ignores_the_retained_error() {
        for (failure, code) in [
            (Failure::PairingRequired, 0),
            (Failure::Pairing(0xff), 0xff),
            (Failure::PairingDisconnected(8), 8),
        ] {
            let mut search = Search::Attempt(0);
            search.scan(1, Some(failure), true);
            search.scan(500, Some(failure), false);
            assert_eq!(search, Search::Paused(code));
            search.scan(501, Some(failure), true);
            assert_eq!(search, Search::Cooldown(501));
            search.scan(601, Some(failure), false);
            assert_eq!(search, Search::Listening);
        }
    }

    #[test]
    fn a_failed_start_preserves_local_operation() {
        fn handoff<T: Send>() {}
        handoff::<Radio>();
        let mut radio = Radio {
            central: Err(LinkState::Failed(StartError::Calibration)),
            search: Search::default(),
            peer: None,
        };
        assert_eq!(
            radio.poll(100, true),
            LinkState::Failed(StartError::Calibration)
        );
        assert_eq!(radio.receive(), Ok(None));
        assert!(!radio.send([9, 0x90, 60, 100], 100));
    }
}
