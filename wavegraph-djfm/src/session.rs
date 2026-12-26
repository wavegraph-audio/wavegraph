//! Bridge a single BLE connection to the live decks. Coalesce outbound
//! lamps independently of inbound transport so a busy transmitter can
//! never hold up a Play, Cue, or platter release.

use crate::{
    Status,
    controls::Controls,
    hercules::Surface,
    radio::{LinkState, PeerName},
};
use wavegraph_controller::{mix_ultra::ButtonLights, usb_midi};

#[derive(Default)]
pub(crate) struct Session {
    pub surface: Surface,
    link: LinkState,
    peer: Option<PeerName>,
    ticks: u32,
    rx: u32,
    gaps: u32,
    tx: u32,
    #[cfg(feature = "browser")]
    midi: [[u8; 3]; 3],
    last: Option<u32>,
    lights: ButtonLights,
}

impl Session {
    /// Return true when the caller must release any momentary gestures.
    pub fn transition(&mut self, link: LinkState, peer: PeerName, now: u32) -> bool {
        let was_ready = matches!(self.link, LinkState::Ready(_));
        let ready = matches!(link, LinkState::Ready(_));
        self.link = link;
        // Keep the advertised name through encryption changes. The LCD
        // times each dialog from its first visible frame, even after boot.
        self.ticks = now;
        if ready && !was_ready {
            self.invalidate();
            #[cfg(feature = "browser")]
            {
                self.midi = [[0; 3]; 3];
            }
            self.peer = Some(peer);
        } else if !ready {
            self.peer = None;
        }
        was_ready && !ready
    }

    fn invalidate(&mut self) {
        self.lights.invalidate();
        self.last = None;
    }

    pub fn gap(&mut self, controls: &mut Controls) {
        self.gaps = self.gaps.saturating_add(1);
        self.surface.release(controls);
        self.invalidate();
    }

    /// Only a displacement advances the sender clock for that deck. A
    /// packet for the other deck, a cue jump, or a fader cannot bias it.
    #[cfg(any(target_os = "none", test))]
    pub fn timed(
        &mut self,
        controls: &mut Controls,
        status: Status,
        event: fm1_bluetooth::Received,
        now: u32,
    ) {
        let before = controls.decks.map(|d| (d.cue, d.jog));
        self.receive(controls, status, event.packet, now);
        for (d, (cue, jog)) in controls.decks.iter_mut().zip(before) {
            if d.cue == cue && d.jog != jog {
                d.jog_ms = Some(event.timestamp_ms);
            }
        }
    }

    pub fn receive(&mut self, controls: &mut Controls, status: Status, packet: [u8; 4], now: u32) {
        self.rx = self.rx.saturating_add(1);
        // Capture before mapping so HOME can reveal an unrecognized button.
        // Keep the last three presses or nonzero CCs, newest first. Ignore
        // releases so a click followed by LOAD 1 and LOAD 2 fits on screen.
        #[cfg(feature = "browser")]
        if let Some((0, message @ [0x90..=0x9f | 0xb0..=0xbf, _, 1..=127])) =
            usb_midi::decode(packet)
        {
            self.midi.rotate_right(1);
            self.midi[0] = message;
        }
        if let Some((0, message)) = usb_midi::decode(packet)
            && let Some((deck, mode)) = wavegraph_controller::mix_ultra::pad_mode_press(message)
        {
            self.lights.refresh_pads(deck, mode);
        }
        self.surface.apply(controls, status, packet, now);
    }

    pub fn feedback(
        &mut self,
        controls: &Controls,
        status: Status,
        now: u32,
        mut send: impl FnMut([u8; 4]) -> bool,
    ) {
        // Four deltas every two ticks repaint all 30 lamps in eight
        // bursts. Only cache packets accepted by the endpoint.
        if self.last.is_some_and(|then| now.wrapping_sub(then) < 2) {
            return;
        }
        self.last = Some(now);
        let buttons = self.surface.buttons(controls, &status);
        let count = self.lights.apply(&buttons, now, 4, |message| {
            send(usb_midi::encode(0, message).expect("valid Mix Ultra feedback"))
        });
        self.tx = self.tx.saturating_add(count);
    }

    pub fn publish(&self, status: &mut Status) {
        status.link = self.link;
        status.peer = self.peer;
        status.ticks = self.ticks;
        status.rx = self.rx;
        status.tx = self.tx;
        status.gaps = self.gaps;
        #[cfg(feature = "browser")]
        {
            status.midi = self.midi;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "browser")]
    #[test]
    fn midi_history_includes_unmapped_presses_and_clears_on_reconnect() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let mut status = Status::default();
        let peer = PeerName::from_report(b"DJControl Mix Ultra");
        s.transition(LinkState::Ready(false), peer, 1);
        for packet in [
            [9, 0x90, 0, 127],
            [9, 0x90, 0, 0],
            [11, 0xb0, 1, 1],
            [9, 0x92, 13, 127],
            [8, 0x82, 13, 64],
            [9, 0x90, 1, 42], // Unmapped button.
            [11, 0xb0, 0, 0],
            [0x19, 0x91, 13, 127],
            [9, 0x91, 13, 128],
        ] {
            s.receive(&mut c, status, packet, 2);
        }
        s.transition(LinkState::Ready(true), peer, 3);
        s.publish(&mut status);
        assert_eq!(status.midi, [[0x90, 1, 42], [0x92, 13, 127], [0xb0, 1, 1]]);
        s.transition(LinkState::Scanning, peer, 4);
        s.transition(LinkState::Ready(true), peer, 5);
        s.publish(&mut status);
        assert_eq!(status.midi, [[0; 3]; 3]);
    }

    #[test]
    fn peer_is_visible_exactly_while_midi_is_ready() {
        use LinkState::{Connecting, Discovering, Ready, Scanning};
        let mut s = Session::default();
        let mut status = Status::default();
        let peer = PeerName::from_report(b"DJControl Mix Ultra\0");
        assert_eq!(peer.label(), "DJControl Mix Ultra");
        let start = u32::MAX - 40;
        for (elapsed, link, visible) in [
            (0, Scanning, false),
            (1, Connecting, false),
            (2, Scanning, false),
            (3, Discovering, false),
            (4, Ready(false), true),
            (153, Ready(true), true),
            (203, Ready(true), true),
            (204, Ready(true), true),
            (205, Ready(true), true),
            (206, Scanning, false),
            (207, Ready(true), true),
            (208, Scanning, false),
        ] {
            s.transition(link, peer, start.wrapping_add(elapsed));
            s.publish(&mut status);
            assert_eq!(status.peer, visible.then_some(peer));
        }
    }

    #[test]
    fn led_writes_retry_on_backpressure_and_refresh_after_reconnect() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let mut status = Status::default();
        let peer = PeerName::from_report(b"DJControl Mix Ultra");
        assert!(!s.transition(LinkState::Ready(true), peer, u32::MAX));
        s.feedback(&c, status, u32::MAX, |_| false);
        s.feedback(&c, status, 0, |_| true);
        assert_eq!(s.tx, 0);
        for now in [1, 3, 5, 7, 9, 11] {
            s.feedback(&c, status, now, |_| true);
            assert_eq!(s.tx, 2 * (now + 1));
        }
        // Both CUE lamps go dark during the initial refresh. Send those
        // changes as well as finishing the FX pads and both SYNC lamps.
        let mut burst = heapless::Vec::<_, 4>::new();
        s.feedback(&c, status, 13, |packet| burst.push(packet).is_ok());
        assert_eq!(&burst[..2], &[[9, 0x91, 6, 0], [9, 0x92, 6, 0]]);
        s.feedback(&c, status, 15, |_| true);
        let refreshed =
            u32::try_from(wavegraph_controller::mix_ultra::Buttons::LAMPS).expect("lamp count") + 2;
        assert_eq!(s.tx, refreshed);
        // Every accepted state is cached, including both dark lamps.
        assert_eq!(
            s.lights
                .apply(&s.surface.buttons(&c, &status), 15, 4, |_| true),
            0
        );
        s.receive(&mut c, status, [9, 0x92, 7, 127], 16);
        s.feedback(&c, status, 17, |_| true);
        s.publish(&mut status);
        assert_eq!((status.rx, status.tx), (1, refreshed));
        assert!(s.transition(LinkState::Scanning, peer, 17));
        assert!(!s.transition(LinkState::Ready(false), peer, 18));
        s.feedback(&c, status, 18, |_| true);
        assert_eq!(s.tx, refreshed + 4);
    }

    #[test]
    fn entering_the_same_pad_bank_repaints_its_cached_lamps() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        let repaint = |s: &mut Session, c: &Controls| {
            let mut lamps = heapless::Vec::<_, 30>::new();
            s.lights
                .apply(&s.surface.buttons(c, &status), 0, 30, |message| {
                    lamps.push(message).is_ok()
                });
            lamps
        };
        assert_eq!(repaint(&mut s, &c).len(), 30);
        assert!(repaint(&mut s, &c).is_empty());
        for (note, base, count) in [(0x11, 0x20, 4), (0x0f, 0, 8), (0x11, 0x20, 4)] {
            s.receive(&mut c, status, [9, 0x92, note, 127], 0);
            let lamps = repaint(&mut s, &c);
            assert_eq!(lamps.len(), usize::from(count));
            for slot in 0..count {
                assert!(
                    lamps.iter().any(|p| p[..2] == [0x97, base + slot]),
                    "{lamps:?}"
                );
            }
        }
    }

    #[test]
    fn sync_lamps_follow_one_link_and_ignore_both_release_encodings() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        // Complete the initial repaint, including the first CUE blink.
        for now in [0, 2, 4, 6, 8, 10, 12, 14] {
            s.feedback(&c, status, now, |_| true);
        }
        s.receive(&mut c, status, [9, 0x92, 5, 127], 15);
        s.receive(&mut c, status, [9, 0x92, 5, 0], 15);
        s.receive(&mut c, status, [8, 0x82, 5, 64], 15);
        let mut lamps = heapless::Vec::<_, 4>::new();
        s.feedback(&c, status, 16, |packet| lamps.push(packet).is_ok());
        assert_eq!(&lamps[..], &[[9, 0x91, 5, 127], [9, 0x92, 5, 127]]);

        // A panel press must also update both lamps.
        c.apply(
            |button| button == fm1_controls::Button::Seq,
            |_| false,
            |_| 0,
        );
        lamps.clear();
        s.feedback(&c, status, 18, |packet| lamps.push(packet).is_ok());
        assert_eq!(&lamps[..], &[[9, 0x91, 5, 0], [9, 0x92, 5, 0]]);
    }

    #[test]
    fn dropped_release_recovers_controls_and_preserves_audio_metrics() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let mut status = Status {
            xruns: 7,
            ..Status::default()
        };
        s.receive(&mut c, status, [9, 0x91, 8, 127], 10);
        s.receive(&mut c, status, [11, 0xb0, 0, 0], 10);
        assert!(c.decks[0].hold);
        assert_eq!(c.decks[1].cross, 0);
        s.gap(&mut c);
        s.publish(&mut status);
        assert!(!c.decks[0].hold);
        assert_eq!(c.decks[1].cross, 0);
        assert_eq!((status.gaps, status.xruns), (1, 7));
        assert!(c.buttons()[fm1_controls::buttons::FunctionButtonId::Lfo].available());
        assert_eq!(c.retry, 0);
        c.pairing_failed = true;
        c.apply(
            |button| button == fm1_controls::Button::Env,
            |_| false,
            |_| 0,
        );
        assert_eq!(c.retry, 1);
        assert_eq!(c.decks[1].cross, 0);
        c.apply(
            |button| button == fm1_controls::Button::Lfo,
            |_| false,
            |_| 0,
        );
        assert_eq!(c.decks[1].cross, 128);
        assert!(!c.buttons()[fm1_controls::buttons::FunctionButtonId::Lfo].available());
    }

    #[test]
    fn controller_time_belongs_to_the_moving_deck() {
        let mut c = Controls::new();
        let mut s = Session::default();
        for (packet, timestamp_ms) in [([11, 0xb1, 10, 1], 8187), ([11, 0xb2, 10, 1], 6)] {
            let event = fm1_bluetooth::Received {
                packet,
                timestamp_ms,
                last_timestamp_ms: 6,
            };
            s.timed(&mut c, Status::default(), event, 12);
        }
        assert_eq!(c.decks.map(|d| d.jog_ms), [Some(8187), Some(6)]);
        s.gap(&mut c);
        assert_eq!(c.decks.map(|d| d.jog_ms), [None; 2]);
    }
}
