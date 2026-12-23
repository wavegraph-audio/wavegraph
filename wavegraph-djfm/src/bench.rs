//! Bench builds let a trusted USB host request M-Flasher download mode.
//! Any sender on this MIDI port can interrupt playback and reset the FM-1.

use crate::controls::Controls;
use fm1::usb_midi::{EventPacket, SysEx};

#[cfg(target_os = "none")]
use fm1::{
    Board,
    usb_midi::{self, Identity, MidiDevice, PacketBuffer},
};

// M-Flasher's src/midi.rs calls this SOFT_KEY. The similar 0x7f command
// requests the separate M-UPGRADE protocol, which DJFM does not implement.
const DOWNLOAD: &[u8] = &[0xf0, 0x22, 0x24, 0x35, 0x7d, 0xf7];

/// MIDI Start gives the capture host a repeatable first downbeat without
/// changing the two channel gains, effect assignments, or physical MASTER.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Transport {
    Start,
    Stop,
}

impl Transport {
    fn last(packets: &[EventPacket]) -> Option<Self> {
        // USB MIDI 1.0 CIN 15 carries a single real-time byte. Only cable
        // zero is connected. A batch has one effective transport update.
        packets.iter().rev().find_map(|packet| match packet {
            [0x0f, 0xfa, _, _] => Some(Self::Start),
            [0x0f, 0xfc, _, _] => Some(Self::Stop),
            _ => None,
        })
    }

    pub(crate) fn apply(self, controls: &mut Controls) {
        for deck in &mut controls.decks {
            deck.playing = self == Self::Start;
            if deck.playing {
                deck.cue = deck.cue.wrapping_add(1);
            }
        }
    }
}

#[derive(Default)]
struct Request {
    session: Option<u32>,
    frame: SysEx<6>,
}

impl Request {
    fn received(&mut self, session: Option<u32>, packets: &[EventPacket]) -> bool {
        // The two halves may reach different polls, but a reconnect or
        // suspend must never let one host finish another host's request.
        if session != self.session {
            self.frame.reset();
            self.session = session;
        }
        session.is_some()
            && packets
                .iter()
                .any(|&p| self.frame.push(p) == Some(DOWNLOAD))
    }
}

/// CPU0 owns the USB device and polls it once per millisecond.
#[cfg(target_os = "none")]
pub(crate) struct Bench {
    device: Option<fm1::Cpu0<MidiDevice>>,
    request: Request,
}

#[cfg(target_os = "none")]
impl Bench {
    pub(crate) fn new(board: &Board) -> Self {
        let port = board.take_usb().expect("one USB device");
        let id = Identity {
            vendor_id: 0x1209,
            product_id: 1,
            manufacturer: "fm1-rust",
            product: "WaveGraph DJFM FM-1",
        };
        let device = if fm1::identity::chip_id() == Some(0x6f01) {
            // SAFETY: use WaveGraph FM-1's qualified 0x6f01 profile only.
            // CPU0 dedicates USB0 and the idle WL82 copy engine and its IRQ
            // to the BSP. CPU1 runs DSP, and SPI and audio use other engines.
            // This bench assumes USB0 stays inside its permanent arenas,
            // fresh DONE plus SSYNC retires all private copies, and the
            // loader quiesces both masters before reusing RAM on reset.
            Some(unsafe { port.into_midi_with_dma_copy(id) })
        } else {
            // The checked path detaches USB when DMA bounds are unavailable.
            port.try_into_midi(id).ok()
        };
        Self {
            device: device.map(fm1::Cpu0::from),
            request: Request::default(),
        }
    }

    pub(crate) fn detach(&mut self) {
        drop(self.device.take());
    }

    pub(crate) fn poll(&mut self) -> Option<Transport> {
        let device = self.device.as_mut()?;
        device.poll();
        let mut buffer = PacketBuffer::default();
        let events = device.receive(&mut buffer);
        let session = device.session();
        if self.request.received(session, events) {
            // Detach before CPU0 holds the worker and resets both cores.
            self.detach();
            wavegraph_fm1_core::peer::download();
        }
        session.and_then(|_| Transport::last(events))
    }
}

/// Called only on the terminal panic path. A failed DMA job may still
/// access its buffers. Keep them reserved until a clean completion or power-off.
#[cfg(target_os = "none")]
pub(crate) fn quiesce_on_fault() {
    if fm1::identity::core_id() != Some(0) || usb_midi::copy_fault().is_none() {
        return;
    }
    unsafe extern "C" {
        fn fm1_cli();
    }
    // SAFETY: CPU0 owns terminal shutdown. The BSP has detached USB and
    // quarantined the engine. No worker storage is reused during the wait.
    unsafe {
        fm1_cli();
        fm1::cpu1::stop();
    }
    while !usb_midi::copy_fault_status().is_some_and(|status| status.completed) {
        core::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: EventPacket = [4, 0xf0, 0x22, 0x24];
    const END: EventPacket = [7, 0x35, 0x7d, 0xf7];

    #[test]
    fn only_real_time_on_cable_zero_can_start_or_stop_both_records() {
        let mut c = Controls::new();
        c.focus = 1;
        c.decks[1].gain = 0;
        let start = [15, 0xfa, 0, 0];
        let stop = [15, 0xfc, 0, 0];
        assert_eq!(
            Transport::last(&[[0x1f, 0xfa, 0, 0], [0x09, 0xfa, 0, 0]]),
            None
        );
        Transport::last(&[stop, start])
            .expect("start")
            .apply(&mut c);
        assert!(c.decks.iter().all(|d| d.playing && d.cue == 1));
        Transport::last(&[start, stop]).expect("stop").apply(&mut c);
        assert!(c.decks.iter().all(|d| !d.playing && d.cue == 1));
        assert_eq!((c.focus, c.decks[1].gain), (1, 0));
    }

    #[test]
    fn accepts_the_soft_key_across_polls_and_realtime_events() {
        let mut request = Request::default();
        assert!(request.received(Some(1), &[START, END]));
        assert!(!request.received(Some(1), &[START]));
        assert!(!request.received(Some(1), &[[0xf, 0xf8, 0, 0]]));
        assert!(request.received(Some(1), &[END]));
        assert!(!request.received(Some(1), &[END]));
    }

    #[test]
    fn rejects_other_commands_cables_and_broken_frames() {
        let mut request = Request::default();
        for packets in [
            [START, [7, 0x35, 0x7f, 0xf7]],
            [START, [7, 0x35, 0x7d, 0]],
            [[0x14, 0xf0, 0x22, 0x24], [0x17, 0x35, 0x7d, 0xf7]],
            [START, [9, 0x90, 60, 100]],
            [START, [4, 1, 2, 3]],
        ] {
            assert!(!request.received(Some(1), &packets));
            assert!(!request.received(Some(1), &[END]));
        }
    }

    #[test]
    fn resets_partial_frames_on_session_change_or_disconnect() {
        let mut request = Request::default();
        assert!(!request.received(Some(1), &[START]));
        assert!(!request.received(Some(2), &[END]));
        assert!(!request.received(Some(2), &[START]));
        assert!(!request.received(None, &[]));
        assert!(!request.received(Some(2), &[END]));
        assert!(!request.received(None, &[START, END]));
        assert!(request.received(Some(3), &[START, END]));
    }
}
