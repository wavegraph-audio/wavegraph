//! Bridge a single BLE connection to the live decks. Coalesce outbound
//! lamps independently of inbound transport so a busy transmitter can
//! never hold up a Play, Cue, or platter release.

use crate::{
    Status,
    controls::Controls,
    hercules::Surface,
    radio::{LinkState, PeerName},
};

#[derive(Default)]
pub(crate) struct Session {
    pub surface: Surface,
    link: LinkState,
    banner: Option<(u32, PeerName)>,
    rx: u32,
    gaps: u32,
    tx: u32,
    last: Option<u32>,
    sent: [[u8; 4]; 20],
}

impl Session {
    /// Return true when the caller must release any momentary gestures.
    pub fn transition(&mut self, link: LinkState, peer: PeerName, now: u32) -> bool {
        let was_ready = matches!(self.link, LinkState::Ready(_));
        let ready = matches!(link, LinkState::Ready(_));
        self.link = link;
        // Show the first MIDI-ready edge for 1.5 seconds, even on idle
        // decks. Use the board clock so missed LCD frames cannot extend
        // the banner. Encryption changes on the same link do not retrigger it.
        const DURATION: u32 = 3 * fm1::time::Timers::TICK_HZ / 2;
        if ready && !was_ready {
            self.invalidate();
            self.banner = Some((now, peer));
        } else if !ready
            || self
                .banner
                .is_some_and(|(start, _)| now.wrapping_sub(start) >= DURATION)
        {
            self.banner = None;
        }
        was_ready && !ready
    }

    fn invalidate(&mut self) {
        // Zero has no MIDI status byte, so even unlit pads will refresh.
        self.sent.fill([0; 4]);
        self.last = None;
    }

    pub fn gap(&mut self, controls: &mut Controls) {
        self.gaps = self.gaps.saturating_add(1);
        self.surface.release(controls);
        self.invalidate();
    }

    pub fn receive(&mut self, controls: &mut Controls, status: Status, packet: [u8; 4], now: u32) {
        self.rx = self.rx.saturating_add(1);
        self.surface.apply(controls, status, packet, now);
    }

    pub fn feedback(
        &mut self,
        controls: &Controls,
        status: Status,
        now: u32,
        mut send: impl FnMut([u8; 4]) -> bool,
    ) {
        // At 100 Hz, four deltas every two ticks repaint all 20 lamps
        // in five bursts. Only cache packets accepted by the endpoint.
        if self.last.is_some_and(|then| now.wrapping_sub(then) < 2) {
            return;
        }
        self.last = Some(now);
        let desired = self.surface.leds(controls, status);
        let mut count = 0_u8;
        for (old, new) in self.sent.iter_mut().zip(desired) {
            if *old == new {
                continue;
            }
            if !send(new) {
                break;
            }
            self.tx = self.tx.saturating_add(1);
            *old = new;
            count = count.saturating_add(1);
            if count == 4 {
                break;
            }
        }
    }

    pub fn publish(&self, status: &mut Status) {
        status.link = self.link;
        status.banner = self.banner.map(|(_, peer)| peer);
        status.rx = self.rx;
        status.tx = self.tx;
        status.gaps = self.gaps;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_waits_for_midi_and_only_returns_on_reconnect() {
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
            (154, Ready(true), false),
            (155, Ready(true), false),
            (156, Scanning, false),
            (157, Ready(true), true),
            (158, Scanning, false),
        ] {
            s.transition(link, peer, start.wrapping_add(elapsed));
            s.publish(&mut status);
            assert_eq!(status.banner, visible.then_some(peer));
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
        for now in [1, 3, 5, 7, 9] {
            s.feedback(&c, status, now, |_| true);
            assert_eq!(s.tx, 2 * (now + 1));
        }
        s.feedback(&c, status, 11, |_| true);
        assert_eq!(s.tx, 20);
        s.receive(&mut c, status, [9, 0x92, 7, 127], 12);
        s.feedback(&c, status, 13, |_| true);
        s.publish(&mut status);
        assert_eq!((status.rx, status.tx), (1, 22));
        assert!(s.transition(LinkState::Scanning, peer, 13));
        assert!(!s.transition(LinkState::Ready(false), peer, 14));
        s.feedback(&c, status, 14, |_| true);
        assert_eq!(s.tx, 26);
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
        assert!(c.leds().is_on(fm1_controls::Button::Lfo));
        assert_eq!(c.retry, 0);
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
        assert!(!c.leds().is_on(fm1_controls::Button::Lfo));
    }
}
