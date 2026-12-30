//! Bridge a single BLE connection to the live decks. Coalesce outbound
//! lamps independently of inbound transport so a busy transmitter can
//! never hold up a Play, Cue, or platter release.

use crate::{
    Status,
    controller::Surface,
    controls::Controls,
    radio::{LinkState, Peer, PeerName},
};
use wavegraph_controller::{LedWrites, panel::ButtonLights, usb_midi};

// A successful send only queues a command. DJFM gets no per-lamp
// acknowledgement, so revisit every binding, including dark lamps.
#[derive(Default)]
struct Refresh {
    pending: u64,
    last_tx: u32,
    status: u8,
    visited: u64,
}

impl Refresh {
    // Only this session feeds the MIDI queue. If a refresh follows a
    // different status, the encoder must emit its status byte even if
    // both messages end up in one BLE packet.
    fn offer(
        &mut self,
        message: [u8; 3],
        now: u32,
        send: &mut impl FnMut([u8; 4]) -> bool,
    ) -> bool {
        if !send(usb_midi::encode(0, message).expect("valid controller feedback")) {
            return false;
        }
        self.last_tx = now;
        self.status = message[0];
        true
    }

    fn next(&self, messages: &[[u8; 3]], visited: u64) -> Option<(u64, [u8; 3])> {
        // Prefer an unvisited lamp. If every remaining lamp has the
        // preceding status, repeat one current value on another channel.
        // That makes the blocked channel eligible on the next quiet turn.
        // A single-channel map must reuse the preceding status instead.
        let mut repeat = None;
        let mut same = None;
        for (slot, &message) in messages.iter().enumerate() {
            let bit = 1_u64 << slot;
            if message[0] == self.status {
                if visited & bit == 0 && same.is_none() {
                    same = Some((bit, message));
                }
            } else if visited & bit == 0 {
                return Some((bit, message));
            } else {
                repeat = Some((bit, message));
            }
        }
        repeat.or(same)
    }

    fn repair(
        &mut self,
        interval_ms: Option<core::num::NonZeroU16>,
        messages: &[[u8; 3]],
        now: u32,
        send: &mut impl FnMut([u8; 4]) -> bool,
    ) -> bool {
        let Some(ms) = interval_ms else {
            return false;
        };
        // The clock advances in 10 ms ticks. Round up so a profile's
        // minimum quiet time is respected even across counter wrap.
        let ticks = u32::from(ms.get()).div_ceil(10);
        if now.wrapping_sub(self.last_tx) < ticks {
            return false;
        }
        // Pending entries are addresses, never old velocities. Use the
        // same status rule for a repeat as for an ordinary repair.
        let visited = if self.pending == 0 {
            self.visited
        } else {
            !self.pending
        };
        let Some((bit, message)) = self.next(messages, visited) else {
            return false;
        };
        if !self.offer(message, now, send) {
            return false;
        }
        if self.pending != 0 {
            self.pending &= !bit;
            return true;
        }
        // Slots stay fixed for the connection. Count only mapped lamps,
        // including those that are dark, and retry using current values.
        self.visited |= bit;
        if self.visited.count_ones() == u32::try_from(messages.len()).expect("bounded lamp count") {
            self.visited = 0;
        }
        true
    }
}

#[derive(Default)]
pub(crate) struct Session {
    #[cfg(feature = "led-lab")]
    isolated: bool,
    #[cfg(feature = "led-lab")]
    trial: crate::led_lab::Trial,
    pub surface: Surface,
    link: LinkState,
    peer: Option<PeerName>,
    ticks: u32,
    rx: u32,
    gaps: u32,
    tx: u32,
    midi: [[u8; 3]; 3],
    last: Option<u32>,
    lights: ButtonLights,
    refresh: Refresh,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn mix_ultra() -> Self {
        let mut session = Self::default();
        session.transition(LinkState::Ready(true), Peer::mix_ultra(), 0);
        session
    }

    /// Return true when the caller must release any momentary gestures.
    pub fn transition(&mut self, link: LinkState, peer: impl Into<Option<Peer>>, now: u32) -> bool {
        self.link = link;
        // Keep the advertised name through encryption changes. The LCD
        // times each dialog from its first visible frame, even after boot.
        self.ticks = now;
        let peer = peer.into().filter(|_| matches!(link, LinkState::Ready(_)));
        let name = peer.map(|p| p.name);
        if self.peer == name {
            return false;
        }
        let release = self.peer.is_some();
        self.peer = name;
        self.surface.mapping = peer.map(|p| p.mapping);
        if peer.is_some() {
            self.invalidate();
            self.midi = [[0; 3]; 3];
        }
        release
    }

    fn invalidate(&mut self) {
        #[cfg(feature = "led-lab")]
        {
            self.trial = crate::led_lab::Trial::default();
            self.isolated = false;
        }
        self.lights.invalidate();
        self.refresh = Refresh::default();
        self.last = None;
    }

    pub fn gap(&mut self, controls: &mut Controls) {
        self.gaps = self.gaps.saturating_add(1);
        self.surface.release(controls);
        // An RX gap does not drain MIDI already waiting for transmission.
        let previous = self.refresh.status;
        self.invalidate();
        self.refresh.status = previous;
    }

    #[cfg(all(feature = "led-lab", any(target_os = "none", test)))]
    pub fn tick(&mut self, controls: &mut Controls, now: u32) {
        let Some(mapping) = self.surface.mapping else {
            return;
        };
        controls.lab.connect(mapping);
        if controls.lab.open {
            if !self.isolated {
                self.surface.release(controls);
                self.isolated = true;
            }
        } else {
            self.surface.tick(controls, now);
        }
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
        let Some(mapping) = self.surface.mapping else {
            return;
        };
        self.rx = self.rx.saturating_add(1);
        #[cfg(feature = "led-lab")]
        if controls.lab.open {
            // Selecting a physical bank must not create cues or start playback.
            return;
        }
        // Capture before mapping so HOME can reveal an unrecognized button.
        // Keep the last three presses or nonzero CCs, newest first. Ignore
        // releases so a click followed by LOAD 1 and LOAD 2 fits on screen.
        let Some((0, message)) = usb_midi::decode(packet) else {
            return;
        };
        if matches!(message, [0x90..=0x9f | 0xb0..=0xbf, _, 1..=127]) {
            self.midi.rotate_right(1);
            self.midi[0] = message;
        }
        mapping.refresh_pad_press(&mut self.lights, message);
        self.surface.apply(controls, status, packet, now);
    }

    pub fn feedback(
        &mut self,
        controls: &Controls,
        status: Status,
        now: u32,
        mut send: impl FnMut([u8; 4]) -> bool,
    ) {
        let Some(mapping) = self.surface.mapping else {
            return;
        };
        #[cfg(feature = "led-lab")]
        {
            if controls.lab.open {
                if controls.lab.connected_to(mapping) {
                    self.tx = self
                        .tx
                        .saturating_add(self.trial.poll(controls.lab, now, send));
                }
                return;
            }
            if self.isolated || self.trial.report.active {
                self.invalidate();
            }
        }
        let profile = mapping.pad_leds();
        // Burst preserves the existing four-event, 20 ms poll. A paced
        // profile admits a single event per configured 10 ms clock gap.
        let (budget, gap) = if profile.gap_ms == 0 {
            (4, 2)
        } else {
            (1, u32::from(profile.gap_ms) / 10)
        };
        if self.last.is_some_and(|then| now.wrapping_sub(then) < gap) {
            return;
        }
        self.last = Some(now);
        let buttons = self.surface.buttons(controls, &status);
        let feedback = mapping.ble_feedback(&buttons, now, &mut self.lights);

        // Even a rejected first change owns this poll. A zero accepted
        // count alone would mistake a full queue for an idle controller.
        let mut attempted = false;
        #[cfg(feature = "led-lab")]
        let priority = controls.lab.fast;
        #[cfg(not(feature = "led-lab"))]
        let priority = profile.changed_first;
        let repeat = profile.writes == LedWrites::Repeat;
        let previous = self.refresh.status;
        let mut count = feedback.apply_ble(&mut self.lights, previous, budget, |message| {
            attempted = true;
            let accepted = self.refresh.offer(message, now, &mut send);
            if accepted
                && (repeat || (priority && mapping.repair_leds()))
                && let Some(slot) = feedback.changed_pad(message)
            {
                self.refresh.pending |= 1_u64 << slot;
            }
            accepted
        });

        // Repeat is independent of the optional idle sweep. Never replay
        // an old selection after a busy interval or a rapid second press.
        let interval = if repeat && self.refresh.pending != 0 {
            core::num::NonZeroU16::new(40)
        } else {
            mapping.repair_interval_ms()
        };
        if !attempted
            && self
                .refresh
                .repair(interval, feedback.messages(), now, &mut send)
        {
            count = 1;
        }
        self.tx = self.tx.saturating_add(count);
    }

    pub fn publish(&self, status: &mut Status) {
        #[cfg(feature = "led-lab")]
        {
            status.lab = if self.peer.is_some() {
                self.trial.report
            } else {
                crate::led_lab::Report::default()
            };
        }
        status.link = self.link;
        status.peer = self.peer;
        status.ticks = self.ticks;
        status.rx = self.rx;
        status.tx = self.tx;
        status.gaps = self.gaps;
        status.midi = self.midi;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_controller::panel::Buttons;

    #[test]
    fn unknown_and_disconnected_peers_cannot_send_controls_or_receive_lamps() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        let check = |s: &mut Session, c: &mut Controls| {
            let before = *c;
            s.receive(c, status, [9, 0x91, 7, 127], 0);
            assert_eq!(*c, before);
            let mut sent = false;
            s.feedback(c, status, 0, |_| {
                sent = true;
                true
            });
            assert!(!sent);
        };
        check(&mut s, &mut c);
        let unknown = Peer::from_report(b"Unknown MIDI controller");
        assert!(!s.transition(LinkState::Ready(true), unknown, 1));
        check(&mut s, &mut c);
        let peer = Peer::mix_ultra();
        assert!(!s.transition(LinkState::Ready(true), peer, 2));
        assert_eq!(s.surface.mapping, Some(peer.mapping));
        assert!(s.transition(LinkState::Scanning, peer, 3));
        check(&mut s, &mut c);
    }

    #[test]
    fn original_mix_paints_both_layers_and_ignores_ultra_only_buttons() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        let peer = Peer::from_report(b"DJControl Mix").expect("original Mix");
        s.transition(LinkState::Ready(true), peer, 0);
        for packet in [
            [9, 0x90, 0, 127],
            [9, 0x91, 0x0d, 127],
            [9, 0x91, 0x11, 127],
            [9, 0x96, 4, 127],
            [9, 0x97, 0x22, 127],
        ] {
            s.receive(&mut c, status, packet, 0);
        }
        assert_eq!(c, Controls::new());
        for packet in [[9, 0x96, 3, 127], [8, 0x86, 11, 0], [9, 0x92, 7, 127]] {
            s.receive(&mut c, status, packet, 0);
        }
        assert_eq!(c.cues[0].hot(3), Some(0));
        assert!(c.decks[1].playing);
        let mut sent = heapless::Vec::<_, 22>::new();
        for now in (0..=10).step_by(2) {
            s.feedback(&c, status, now, |packet| sent.push(packet).is_ok());
        }
        assert_eq!(sent.len(), 22);
        for note in [3, 11] {
            assert!(sent.contains(&[9, 0x96, note, 126]));
        }
        s.receive(&mut c, status, [9, 0x96, 3, 127], 11);
        assert!(c.cues[0].previewing());
        s.gap(&mut c);
        assert_eq!(c.decks.map(|d| d.playing), [false, true]);
    }

    #[test]
    fn ddj_refresh_revisits_all_22_lamps_and_retries_the_live_pad() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        let peer = Peer::from_report(b"DDJ-200_3").expect("DDJ");
        s.transition(LinkState::Ready(true), peer, 0);
        for packet in [
            [9, 0x90, 11, 127],
            [9, 0x91, 11, 127],
            [9, 0x99, 7, 127],
            [8, 0x8a, 7, 5],
        ] {
            s.receive(&mut c, status, packet, 0);
        }
        assert_eq!(c.cues[1].hot(7), Some(0));
        let mut initial = heapless::Vec::<_, 22>::new();
        for now in (0..=10).step_by(2) {
            s.feedback(&c, status, now, |packet| initial.push(packet).is_ok());
        }
        assert_eq!(initial.len(), 22);
        assert!(initial.contains(&[9, 0x99, 7, 127]));
        assert!(initial.contains(&[9, 0x97, 7, 0]));
        // Check that a sweep visits exactly the lamps in this profile.
        let mut seen = [0_u32; 22];
        for now in 11..=300 {
            s.feedback(&c, status, now, |packet| {
                let i = initial.iter().position(|p| *p == packet).expect("DDJ lamp");
                seen[i] = seen[i].saturating_add(1);
                true
            });
        }
        assert!(seen.iter().all(|&n| n >= 2));
        s.receive(&mut c, status, [9, 0x9a, 7, 127], 301);
        assert_eq!(c.cues[1].hot(7), None);
        let mut attempts = heapless::Vec::<_, 2>::new();
        for now in [302, 304] {
            s.feedback(&c, status, now, |packet| {
                attempts.push(packet).expect("one message per poll");
                now == 304
            });
        }
        assert_eq!(&attempts[..], &[[9, 0x99, 7, 0]; 2]);
    }

    #[test]
    fn reconnect_switches_both_the_decoder_and_the_lamp_cache() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let status = Status::default();
        let ddj = Peer::from_report(b"DDJ-FLX2_16").expect("numbered DDJ");
        s.transition(LinkState::Ready(false), ddj, 0);
        // On a DDJ, master CC 0 is deck A's tempo. Ignore the fine byte.
        for packet in [[11, 0xb0, 0, 64], [11, 0xb0, 0, 127], [11, 0xb0, 32, 0]] {
            s.receive(&mut c, status, packet, 1);
        }
        assert_eq!((c.decks[0].pitch, c.crossfader), (80, 64));
        s.receive(&mut c, status, [9, 0x91, 11, 127], 2);
        assert_eq!(c.decks.map(|d| d.playing), [false, true]);
        let mut burst = heapless::Vec::<_, 4>::new();
        s.feedback(&c, status, 2, |packet| burst.push(packet).is_ok());
        assert_eq!(burst[0], [9, 0x90, 11, 127]);
        assert!(s.transition(LinkState::Scanning, ddj, 3));
        s.surface.release(&mut c);

        // On the Ultra those bytes move the crossfader. Even unchanged
        // values must be sent to the new addresses on the first poll.
        let ultra = Peer::from_report(b"DJControl Mix Ultra").expect("Ultra");
        s.transition(LinkState::Ready(true), ultra, 4);
        s.receive(&mut c, status, [11, 0xb0, 0, 127], 4);
        assert_eq!(c.crossfader, 127);
        burst.clear();
        s.feedback(&c, status, 4, |packet| burst.push(packet).is_ok());
        assert_eq!(burst[0], [9, 0x91, 7, 127]);
    }

    #[test]
    fn idle_repair_is_optional_and_cycles_only_mapped_lamps() {
        let mut refresh = Refresh::default();
        let lamps = [[0x91, 6, 127], [0x91, 7, 0]];
        let mut sent = heapless::Vec::<_, 3>::new();
        let mut send = |event| sent.push(event).is_ok();
        let slow = core::num::NonZeroU16::new(40);
        assert!(!refresh.repair(None, &lamps, u32::MAX, &mut send));
        assert!(!refresh.repair(slow, &[], 4, &mut send));
        assert!(!refresh.repair(slow, &lamps, 3, &mut send));
        let odd = core::num::NonZeroU16::new(21);
        assert!(!refresh.repair(odd, &lamps, 2, &mut send));
        for now in [4, 8, 12] {
            assert!(refresh.repair(slow, &lamps, now, &mut send));
        }
        assert_eq!(
            &sent[..],
            &[[9, 0x91, 6, 127], [9, 0x91, 7, 0], [9, 0x91, 6, 127]]
        );
    }

    #[test]
    fn midi_history_includes_unmapped_presses_and_clears_on_reconnect() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let mut status = Status::default();
        let peer = Peer::from_report(b"DJControl Mix Ultra").expect("Mix Ultra");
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
        let peer = Peer::from_report(b"DJControl Mix Ultra\0").expect("Mix Ultra");
        assert_eq!(peer.name.label(), "DJControl Mix Ultra");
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
            assert_eq!(status.peer, visible.then_some(peer.name));
        }
    }

    #[test]
    fn silent_loss_of_either_fx_edge_heals_on_both_decks() {
        for channel in [0x96, 0x97] {
            let mut s = Session::mix_ultra();
            let mut c = Controls::new();
            let status = Status::default();
            let mut pads = [false; 4];
            for now in 0..=616 {
                // Start on pad 1. Select 3 and then 1 through the same
                // MIDI input as the controller, allowing a sweep after each.
                let press = match now {
                    30 => Some(0x22),
                    316 => Some(0x20),
                    _ => None,
                };
                if let Some(note) = press {
                    s.receive(&mut c, status, [9, channel, note, 127], now);
                }

                // Lose the new light on the first press and the old
                // light's OFF on the return. The queue accepts both.
                s.feedback(&c, status, now, |[_, ch, note, value]| {
                    if ch == channel
                        && (0x20..=0x23).contains(&note)
                        && !matches!((now, value), (30, 127) | (316, 0))
                    {
                        pads[usize::from(note & 3)] = value != 0;
                    }
                    true
                });
                match now {
                    29 | 616 => assert_eq!(pads, [true, false, false, false]),
                    30 => assert_eq!(pads, [false; 4]),
                    315 => assert_eq!(pads, [false, false, true, false]),
                    316 => assert_eq!(pads, [true, false, true, false]),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn refresh_repairs_silent_hot_cue_set_and_clear() {
        let (mut s, mut c, _) = rolling(14);
        let status = Status::default();
        let mut lit = false;
        for (start, note, wanted) in [(16, 7, true), (216, 15, false)] {
            // Pad 8 sets a hot cue. Shift plus the same pad clears it.
            s.receive(&mut c, status, [9, 0x96, note, 127], start);
            let mut initial = None;
            s.feedback(&c, status, start, |packet| {
                if let [9, 0x96, 7, value] = packet {
                    initial = Some(value != 0);
                }
                true
            });
            assert_eq!(initial, Some(wanted));
            assert_ne!(lit, wanted);

            // Ignore the initial write and apply only later feedback.
            for offset in 1..200 {
                s.feedback(&c, status, start.wrapping_add(offset), |packet| {
                    if let [9, 0x96, 7, value] = packet {
                        lit = value != 0;
                    }
                    true
                });
            }
            assert_eq!(lit, wanted);
        }
    }

    fn lamp_count() -> u32 {
        u32::try_from(Buttons::MAX_LAMPS).expect("lamp count")
    }

    // Playing both decks keeps the transport lamps steady for these tests.
    fn rolling(end: u32) -> (Session, Controls, [u8; 4]) {
        let mut s = Session::mix_ultra();
        let mut c = Controls::new();
        for deck in &mut c.decks {
            deck.playing = true;
        }
        let mut last = [0; 4];
        // Four messages per poll, two ticks apart. Finish exactly at end.
        let span = lamp_count().div_ceil(4).saturating_sub(1).saturating_mul(2);
        for offset in (0..=span).step_by(2) {
            let now = end.wrapping_sub(span).wrapping_add(offset);
            s.feedback(&c, Status::default(), now, |packet| {
                last = packet;
                true
            });
        }
        assert_eq!(s.tx, lamp_count());
        (s, c, last)
    }

    #[test]
    fn live_fx_changes_match_the_alternating_mix_ultra_packet() {
        use fm1_bluetooth::midi::{Encode, Encoder};

        let (mut s, mut c, _) = rolling(14);
        let status = Status::default();
        // A forward step, a reverse step, and both algorithm selectors.
        for (now, old, new) in [(16, 32, 33), (18, 33, 32), (20, 36, 39), (22, 39, 37)] {
            for channel in [0x96, 0x97] {
                s.receive(&mut c, status, [9, channel, new, 127], now);
            }
            let mut encoder = Encoder::new();
            let mut bytes = [0; 20];
            let mut packet = encoder.begin(&mut bytes);
            s.feedback(&c, status, now, |event| {
                assert_eq!(packet.add(event, 0), Encode::Added);
                true
            });
            assert_eq!(
                packet.as_bytes(),
                [
                    128, 128, 0x96, old, 0, 128, 0x97, old, 0, 128, 0x96, new, 127, 128, 0x97, new,
                    127,
                ]
            );
        }
    }

    #[test]
    fn single_deck_retries_never_cache_a_refused_change_or_replay_a_stale_value() {
        let (mut s, mut c, mut last) = rolling(14);
        let status = Status::default();
        // Deck B also sent the last message of the initial repaint.
        assert_eq!(last[1], 0x97);
        s.receive(&mut c, status, [9, 0x97, 0x22, 127], 16);
        let mut accepted = Vec::new();
        s.feedback(&c, status, 16, |event| {
            assert_ne!(last[1], event[1]);
            if accepted.len() == 2 {
                return false;
            }
            accepted.push(event);
            last = event;
            true
        });
        assert_eq!(accepted, [[9, 0x96, 0x20, 127], [9, 0x97, 0x20, 0]]);
        s.receive(&mut c, status, [9, 0x97, 0x23, 127], 17);
        accepted.clear();
        s.feedback(&c, status, 18, |event| {
            assert_ne!(last[1], event[1]);
            accepted.push(event);
            last = event;
            true
        });
        assert_eq!(accepted, [[9, 0x96, 0x23, 0], [9, 0x97, 0x23, 127]]);
    }

    #[cfg(feature = "led-lab")]
    #[test]
    fn priority_repair_coalesces_pad_changes_and_retries_the_live_selection() {
        let (mut s, mut c, _) = rolling(14);
        let status = Status::default();
        c.lab.fast = true;
        for (now, note) in [(16, 0x22), (18, 0x23)] {
            s.receive(&mut c, status, [9, 0x96, note, 127], now);
            s.feedback(&c, status, now, |_| true);
        }
        assert_eq!(s.refresh.pending.count_ones(), 3);
        let mut early = false;
        s.feedback(&c, status, 19, |_| {
            early = true;
            true
        });
        assert!(!early);
        s.feedback(&c, status, 20, |_| false);
        assert_eq!(s.refresh.pending.count_ones(), 3);
        let mut sent = Vec::new();
        for now in (22..=32).step_by(2) {
            s.feedback(&c, status, now, |event| {
                if event[1] == 0x96 {
                    sent.push(event);
                }
                true
            });
        }
        assert_eq!(
            sent,
            [[9, 0x96, 0x20, 0], [9, 0x96, 0x22, 0], [9, 0x96, 0x23, 127]]
        );
        assert_eq!(s.refresh.pending, 0);
    }

    #[test]
    fn every_lamp_gets_explicit_status_even_in_a_backlogged_packet() {
        use fm1_bluetooth::midi::{Encode, Encoder};

        let end = u32::MAX - 1;
        let (mut s, c, mut previous) = rolling(end);
        let status = Status::default();
        let buttons = s.surface.buttons(&c, &status);
        let frame = s.surface.mapping.expect("connected").feedback(&buttons, 0);
        let expected = frame.messages();
        let mut seen = [false; Buttons::MAX_LAMPS];
        for elapsed in 1..=256 {
            let now = end.wrapping_add(elapsed);
            let before = s.tx;
            s.feedback(&c, status, now, |event| {
                // A queued predecessor and the refresh fit in one value.
                // Each must take four bytes after the shared packet header.
                let mut encoder = Encoder::new();
                let mut bytes = [0; 20];
                let mut packet = encoder.begin(&mut bytes);
                assert_eq!(packet.add(previous, 0), Encode::Added);
                assert_eq!(packet.add(event, 20), Encode::Added);
                assert_eq!(packet.as_bytes().len(), 9);
                previous = event;

                let slot = expected
                    .iter()
                    .position(|m| usb_midi::encode(0, *m) == Some(event))
                    .expect("current lamp value");
                seen[slot] = true;
                true
            });
            assert_eq!(
                s.tx.wrapping_sub(before),
                u32::from(elapsed.is_multiple_of(2))
            );
        }
        assert!(seen.into_iter().all(|visited| visited));
    }

    #[test]
    fn refresh_waits_for_changes_and_retries_only_current_values() {
        let (mut s, mut c, _) = rolling(14);
        let status = Status::default();
        let mut refused = None;
        s.feedback(&c, status, 18, |packet| {
            refused = Some(packet);
            false
        });
        assert_eq!(s.tx, lamp_count());
        s.feedback(&c, status, 20, |packet| {
            assert_eq!(Some(packet), refused);
            true
        });
        assert_eq!(s.tx, lamp_count() + 1);

        // An overdue refresh cannot borrow the poll of a rejected
        // change, even if the sender would accept a second attempt.
        s.receive(&mut c, status, [9, 0x96, 0x22, 127], 24);
        let mut attempts = heapless::Vec::<_, 4>::new();
        s.feedback(&c, status, 24, |packet| {
            attempts.push(packet).expect("bounded poll");
            false
        });
        assert_eq!(&attempts[..], &[[9, 0x96, 0x20, 0]]);
        assert_eq!(s.tx, lamp_count() + 1);

        // Move the crossfader (master CC 0) fully left while changing
        // the selected pad. Only the latest selection belongs in the retry.
        s.receive(&mut c, status, [11, 0xb0, 0, 0], 25);
        s.receive(&mut c, status, [9, 0x96, 0x23, 127], 25);
        assert_eq!(c.decks[1].cross, 0);
        attempts.clear();
        s.feedback(&c, status, 26, |packet| attempts.push(packet).is_ok());
        assert_eq!(
            &attempts[..],
            &[[9, 0x96, 0x20, 0], [9, 0x97, 0x23, 0], [9, 0x96, 0x23, 127]]
        );
        assert_eq!(s.tx, lamp_count() + 4);
    }

    #[test]
    fn led_writes_retry_on_backpressure_and_refresh_after_reconnect() {
        let mut s = Session::default();
        let mut c = Controls::new();
        let mut status = Status::default();
        let peer = Peer::from_report(b"DJControl Mix Ultra").expect("Mix Ultra");
        assert!(!s.transition(LinkState::Ready(true), peer, u32::MAX));
        s.feedback(&c, status, u32::MAX, |_| false);
        s.feedback(&c, status, 0, |_| true);
        assert_eq!(s.tx, 0);
        for now in [1, 3, 5, 7, 9, 11] {
            s.feedback(&c, status, now, |_| true);
            assert_eq!(s.tx, 2 * (now + 1));
        }
        // Pause polling until both CUE lamps go dark. Send the changes
        // along with the rest of the initial pad and SYNC repaint.
        let mut burst = heapless::Vec::<_, 4>::new();
        s.feedback(&c, status, 21, |packet| burst.push(packet).is_ok());
        assert_eq!(&burst[..2], &[[9, 0x91, 6, 0], [9, 0x92, 6, 0]]);
        for now in (23..=35).step_by(2) {
            s.feedback(&c, status, now, |_| true);
        }
        let refreshed = lamp_count() + 2;
        assert_eq!(s.tx, refreshed);
        // Every accepted state is cached, including both dark lamps.
        assert_eq!(
            peer.mapping
                .feedback(&s.surface.buttons(&c, &status), 35)
                .apply(&mut s.lights, 4, |_| true),
            0
        );
        s.receive(&mut c, status, [9, 0x92, 7, 127], 36);
        s.feedback(&c, status, 37, |_| true);
        s.publish(&mut status);
        // PLAY was already lit. This poll sends one idle repair.
        assert_eq!((status.rx, status.tx), (1, refreshed + 1));
        assert!(s.transition(LinkState::Scanning, peer, 37));
        assert!(!s.transition(LinkState::Ready(false), peer, 38));
        s.feedback(&c, status, 38, |_| true);
        assert_eq!(s.tx, refreshed + 5);
    }

    #[test]
    fn entering_the_same_pad_bank_repaints_its_cached_lamps() {
        let mut s = Session::mix_ultra();
        let mut c = Controls::new();
        let status = Status::default();
        assert!(c.load_usb(1));
        c.set_bpm(1, 12_000);
        c.decks[1].usb_audio = crate::stream::State::Ready;
        c.decks[1].playing = true;
        s.receive(&mut c, status, [9, 0x97, 0x17, 127], 0);
        let repaint = |s: &mut Session, c: &Controls| {
            let mut lamps = heapless::Vec::<_, { Buttons::MAX_LAMPS }>::new();
            let buttons = s.surface.buttons(c, &status);
            s.surface
                .mapping
                .expect("connected")
                .feedback(&buttons, 0)
                .apply(&mut s.lights, u32::MAX, |message| {
                    lamps.push(message).is_ok()
                });
            lamps
        };
        assert_eq!(repaint(&mut s, &c).len(), Buttons::MAX_LAMPS);
        assert!(repaint(&mut s, &c).is_empty());
        for (note, base) in [
            (0x11, 0x20),
            (0x10, 0x10),
            (0x10, 0x10),
            (0x0f, 0),
            (0x11, 0x20),
        ] {
            s.receive(&mut c, status, [9, 0x92, note, 127], 0);
            let lamps = repaint(&mut s, &c);
            assert_eq!(lamps.len(), 8);
            if note == 0x10 {
                assert!(lamps.contains(&[0x97, 0x17, 127]));
                assert_eq!(lamps.iter().filter(|p| p[2] != 0).count(), 1);
            }
            for slot in 0..8 {
                assert!(
                    lamps.iter().any(|p| p[..2] == [0x97, base + slot]),
                    "{lamps:?}"
                );
            }
        }
        // The hardware owns mode lamps. A shifted selector must not
        // perturb a cached normal bank, but an RX gap invalidates all.
        s.receive(&mut c, status, [9, 0x92, 0x14, 127], 0);
        assert!(repaint(&mut s, &c).is_empty());
        s.gap(&mut c);
        let restored = repaint(&mut s, &c);
        assert_eq!(restored.len(), Buttons::MAX_LAMPS);
        assert!(restored.contains(&[0x97, 0x17, 127]));
    }

    #[test]
    fn sync_lamps_follow_one_link_and_ignore_both_release_encodings() {
        let mut s = Session::mix_ultra();
        let mut c = Controls::new();
        let status = Status::default();
        // Complete the initial repaint, including the first CUE blink.
        for now in (0..=28).step_by(2) {
            s.feedback(&c, status, now, |_| true);
        }
        s.receive(&mut c, status, [9, 0x92, 5, 127], 29);
        s.receive(&mut c, status, [9, 0x92, 5, 0], 29);
        s.receive(&mut c, status, [8, 0x82, 5, 64], 29);
        let mut lamps = heapless::Vec::<_, 4>::new();
        // An idle repair can leave either channel last. Require an
        // explicit status change, then check both exact lamp messages.
        let previous = s.refresh.status;
        s.feedback(&c, status, 30, |packet| lamps.push(packet).is_ok());
        assert_ne!(lamps[0][1], previous);
        lamps.sort_unstable();
        assert_eq!(&lamps[..], &[[9, 0x91, 5, 127], [9, 0x92, 5, 127]]);

        // A panel press must also update both lamps.
        c.apply(
            |button| button == fm1_controls::Button::Seq,
            |_| false,
            |_| 0,
        );
        lamps.clear();
        let previous = s.refresh.status;
        s.feedback(&c, status, 32, |packet| lamps.push(packet).is_ok());
        assert_ne!(lamps[0][1], previous);
        lamps.sort_unstable();
        assert_eq!(&lamps[..], &[[9, 0x91, 5, 0], [9, 0x92, 5, 0]]);
    }

    #[test]
    fn dropped_release_recovers_controls_and_preserves_audio_metrics() {
        let mut s = Session::mix_ultra();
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
        assert!(!c.buttons()[fm1_controls::buttons::FunctionButtonId::Lfo].available());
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
        assert_eq!(c.decks[1].cross, 0);
        s.receive(&mut c, status, [11, 0xb0, 0, 64], 11);
        assert_eq!(c.decks[1].cross, 128);
    }

    #[test]
    fn controller_time_belongs_to_the_moving_deck() {
        let mut c = Controls::new();
        let mut s = Session::mix_ultra();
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
