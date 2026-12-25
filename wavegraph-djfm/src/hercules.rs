//! DJControl Mix Ultra gestures for the two decks.
//!
//! CPU0 applies packets in arrival order, independent of the panel's focus
//! and effect bank. Markers use the last audible Q32 beat positions. Wheel
//! motion accumulates between render blocks, so a burst preserves every turn.

use crate::{
    Status,
    controls::{Controls, Settings},
};
use wavegraph_controller::{Control, Deck, Jog, mix_ultra, usb_midi};

#[derive(Default)]
pub(crate) struct Surface {
    strips: [Strip; 2],
}

#[derive(Default)]
struct Strip {
    marker: u64,
    pads: [Option<u64>; 8],
    button: Cue,
    rim_at: u32,
}

#[derive(Default, PartialEq)]
enum Cue {
    #[default]
    Up,
    Down,
    // Only this jump revision belongs to the held audition. A later
    // panel rewind or pad recall must survive the eventual Cue release.
    Preview(u8),
}

impl Strip {
    fn previewing(&self, d: &Settings) -> bool {
        d.playing && self.button == Cue::Preview(d.cue)
    }

    fn play(&mut self, d: &mut Settings) {
        // PLAY latches a live audition. If a panel stop intervened before
        // this packet, cancel the old release and start a new playback.
        let latch = self.previewing(d);
        if self.button != Cue::Up {
            self.button = Cue::Down;
        }
        if !latch {
            d.playing = !d.playing;
            d.bend = 0;
        }
    }

    fn cue(&mut self, d: &mut Settings, position: u64, pressed: bool) {
        if !pressed {
            if self.previewing(d) {
                d.jump(self.marker);
                d.playing = false;
                d.bend = 0;
            }
            self.button = Cue::Up;
            return;
        }
        if self.button != Cue::Up {
            return;
        }

        // While playing, return to the marker. While paused, set it at
        // the audible head, or audition if already there.
        let preview = !d.playing && position == self.marker;
        if !d.playing {
            self.marker = position;
        }
        d.jump(self.marker);
        d.playing = preview;
        d.bend = 0;
        self.button = if preview {
            Cue::Preview(d.cue)
        } else {
            Cue::Down
        };
    }

    fn jog(&mut self, d: &mut Settings, shifted: bool, gesture: Jog, now: u32) {
        // Count quarter ticks so a paused rim has four times the top's
        // resolution. Shift searches at four times normal top speed.
        let (ticks, scale) = match gesture {
            Jog::Touch(held) => {
                if d.hold != held {
                    d.jog_ms = None;
                }
                d.hold = held;
                if held {
                    d.bend = 0;
                }
                return;
            }
            Jog::Ring(0) | Jog::Top(0) => return,
            Jog::Ring(n) | Jog::Top(n) if shifted => (n, 16),
            Jog::Top(n) => (n, 4),
            Jog::Ring(n) if d.hold || !d.playing => (n, 1),
            Jog::Ring(n) => {
                // The desktop platter adds 1.2% per tick. Limit DJFM to
                // the panel's 4% so the slowest two-beat echo still fits.
                self.tick(d, now);
                d.bend = d.bend.saturating_add(n.saturating_mul(12)).clamp(-40, 40);
                self.rim_at = now;
                return;
            }
        };
        d.bend = 0;
        d.jog = d.jog.wrapping_add(i32::from(ticks).saturating_mul(scale));
    }

    fn tick(&mut self, d: &mut Settings, now: u32) {
        // A panel stop or rewind ends the audition, even if PLAY is
        // pressed again before the physical Cue button comes up.
        if let Cue::Preview(revision) = self.button
            && (!d.playing || revision != d.cue)
        {
            self.button = Cue::Down;
        }
        if !d.playing {
            d.bend = 0;
        }
        if d.bend == 0 {
            return;
        }

        // Round the desktop 1/16 s hold to six 100 Hz ticks. Its release
        // of 1 basis point per 8 frames at 44.1 kHz is about 0.55% per
        // tick. Use 0.6% and advance only by the elapsed release ticks.
        let elapsed = now.wrapping_sub(self.rim_at).saturating_sub(6);
        let decay = i8::try_from(elapsed).unwrap_or(i8::MAX).saturating_mul(6);
        d.bend = d
            .bend
            .saturating_sub(d.bend.clamp(decay.saturating_neg(), decay));
        self.rim_at = self.rim_at.wrapping_add(elapsed);
    }
}

// Map [0, span] to [0, limit] with nearest rounding. MIDI spans are
// 63, 64, or 127. The largest numerator is 127 * 128 + 63.
#[allow(clippy::arithmetic_side_effects, reason = "Bounded MIDI scaling.")]
fn scale(value: u8, span: u8, limit: u8) -> u8 {
    let span = u16::from(span);
    let n = u16::from(value) * u16::from(limit) + span / 2;
    u8::try_from(n / span).expect("at most unity")
}

pub(crate) fn crossfade(c: &mut Controls, position: u8) {
    // Keep the near deck at unity. The far deck ramps linearly from
    // silence at its opposite stop to Q7 unity at the center detent.
    c.crossfader = position;
    let [a, b] = &mut c.decks;
    a.cross = scale(127_u8.saturating_sub(position).min(63), 63, 128);
    b.cross = scale(position.min(64), 64, 128);
}

impl Surface {
    /// Only cable zero carries the controller's three-byte MIDI messages.
    /// Browse and Load address the USB list independently of the live mixer.
    pub(crate) fn apply(
        &mut self,
        controls: &mut Controls,
        status: Status,
        packet: [u8; 4],
        now: u32,
    ) -> bool {
        let Some((0, message)) = usb_midi::decode(packet) else {
            return false;
        };
        // The library owns these gestures only once the list is visible.
        // Keep continuous mixer controls live during the startup greeting.
        #[cfg(feature = "browser")]
        if controls.startup.waiting()
            && (matches!(message, [0x90 | 0x93, 0, _])
                || matches!(
                    mix_ultra::decode(&message),
                    Some(Control::Browse(_) | Control::Load(_))
                ))
        {
            return true;
        }
        // The openDJ Mix Ultra map assigns note 0 to the BROWSER switch
        // on the master and Shift channels. Select on a press and go back
        // on Shift+press. The shared decoder handles turns and LOAD 1/2.
        #[cfg(feature = "browser")]
        match message {
            [0x90, 0, 1..=127] => {
                controls.browser.select();
                return true;
            }
            [0x93, 0, 1..=127] => {
                controls.browser.back();
                return true;
            }
            _ => {}
        }
        let Some(control) = mix_ultra::decode(&message) else {
            return false;
        };
        #[cfg(feature = "browser")]
        if let Control::PlayPause(deck)
        | Control::Cue(deck, _)
        | Control::Rewind(deck)
        | Control::HotCue { deck, .. }
        | Control::Jog { deck, .. } = &control
            && controls.decks[deck.index()].usb
        {
            let i = deck.index();
            let d = &mut controls.decks[i];
            match control {
                Control::PlayPause(_) if d.usb_audio == crate::stream::State::Ready => {
                    d.playing = !d.playing;
                    d.bend = 0;
                }
                Control::Rewind(_) | Control::Cue(_, true) => {
                    d.playing = false;
                    d.bend = 0;
                    d.jump(0);
                }
                // The PCM window owns the physical limits of wheel travel.
                // Hold, direction, and packet timing match the demo decks.
                Control::Jog {
                    gesture, shifted, ..
                } if d.usb_audio == crate::stream::State::Ready || gesture == Jog::Touch(false) => {
                    self.strips[i].jog(d, shifted, gesture, now);
                }
                // Arbitrary hot cues still need decoder preroll.
                _ => {}
            }
            return true;
        }
        let decks = &mut controls.decks;
        match control {
            Control::PlayPause(deck) => self.strips[deck.index()].play(&mut decks[deck.index()]),
            Control::Cue(deck, pressed) => {
                let i = deck.index();
                self.strips[i].cue(&mut decks[i], status.positions[i], pressed);
            }
            Control::Rewind(deck) => {
                let i = deck.index();
                self.strips[i].button = Cue::Up;
                decks[i].jump(0);
                decks[i].playing = false;
                decks[i].bend = 0;
            }
            Control::HotCue { deck, slot, clear } => {
                let i = deck.index();
                let strip = &mut self.strips[i];
                let pad = &mut strip.pads[usize::from(slot)];
                if clear {
                    *pad = None;
                } else if let Some(pos) = *pad {
                    strip.button = Cue::Up;
                    decks[i].jump(pos);
                    decks[i].playing = true;
                    decks[i].bend = 0;
                } else {
                    *pad = Some(status.positions[i]);
                }
            }
            Control::Jog {
                deck,
                shifted,
                gesture,
            } => {
                let i = deck.index();
                self.strips[i].jog(&mut decks[i], shifted, gesture, now);
            }
            Control::Tempo(deck, value) => {
                // The detent at 64 splits the fader into 64 steps toward
                // +8% and 63 toward -8%. Round once to panel tenths.
                let distance = value.abs_diff(64);
                decks[deck.index()].pitch = if value <= 64 {
                    i16::from(scale(distance, 64, 80))
                } else {
                    i16::from(scale(distance, 63, 80)).saturating_neg()
                };
            }
            Control::Volume(deck, value) => decks[deck.index()].gain = scale(value, 127, 100),
            Control::Crossfader(value) => crossfade(controls, value),
            #[cfg(feature = "browser")]
            Control::Browse(ticks) => controls.browser.browse(ticks),
            #[cfg(feature = "browser")]
            Control::Load(deck) => controls
                .browser
                .controller_load(deck, decks[deck.index()].playing),
            _ => return false,
        }
        true
    }

    pub(crate) fn tick(&mut self, controls: &mut Controls, now: u32) {
        for (strip, d) in self.strips.iter_mut().zip(&mut controls.decks) {
            #[cfg(feature = "browser")]
            if d.usb {
                strip.button = Cue::Up;
                strip.marker = 0;
            }
            strip.tick(d, now);
        }
    }

    /// End gestures whose releases may be lost. Keep the mixer in place
    /// so a disconnect cannot bring an off-air deck into the output.
    pub(crate) fn release(&mut self, controls: &mut Controls) {
        for (strip, d) in self.strips.iter_mut().zip(&mut controls.decks) {
            strip.cue(d, 0, false);
            d.hold = false;
            d.jog_ms = None;
            d.bend = 0;
        }
    }

    /// Snapshot in deck order. The sender can compare each packet with
    /// its last successful write and invalidate all twenty after a gap.
    pub(crate) fn leds(&self, controls: &Controls, status: Status) -> [[u8; 4]; 20] {
        let packet = |msg| usb_midi::encode(0, msg).expect("Mix Ultra LED");
        let mut packets = [[0; 4]; 20];
        for (deck, row) in [Deck::A, Deck::B]
            .into_iter()
            .zip(packets.as_chunks_mut::<10>().0)
        {
            let i = deck.index();
            let strip = &self.strips[i];
            let playing = controls.decks[i].playing;
            let cued = !playing && status.positions[i] == strip.marker;
            row[0] = packet(mix_ultra::play_led(deck, playing));
            row[1] = packet(mix_ultra::cue_led(deck, cued));
            for ((slot, pad), led) in (0..8).zip(&strip.pads).zip(&mut row[2..]) {
                *led = packet(mix_ultra::hot_cue_led(deck, slot, pad.is_some()).expect("pad A-H"));
            }
        }
        packets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm1_controls::{Button, Encoder};

    struct Rig {
        surface: Surface,
        controls: Controls,
        status: Status,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                surface: Surface::default(),
                controls: Controls::new(),
                status: Status::default(),
            }
        }

        fn send(&mut self, packet: [u8; 4]) {
            assert!(
                self.surface
                    .apply(&mut self.controls, self.status, packet, 0)
            );
        }

        fn leds(&self) -> [[u8; 4]; 20] {
            self.surface.leds(&self.controls, self.status)
        }
    }

    #[test]
    fn only_known_controls_on_cable_zero_reach_the_fixed_records() {
        let mut r = Rig::new();
        for packet in [
            [0x19, 0x91, 7, 127],
            [8, 0x91, 7, 127],
            [9, 0x91, 7, 128],
            [9, 0x91, 7, 0],
            [9, 0x90, 1, 127],  // NEURAL MIX, next to BROWSER.
            [9, 0x91, 12, 127], // Headphone cue, not LOAD.
            [0x19, 0x90, 0, 127],
            #[cfg(not(feature = "browser"))]
            [9, 0x90, 0, 127],
            #[cfg(not(feature = "browser"))]
            [9, 0x93, 0, 127],
            #[cfg(not(feature = "browser"))]
            [9, 0x92, 13, 127],
            #[cfg(not(feature = "browser"))]
            [11, 0xb0, 1, 1],
        ] {
            assert!(!r.surface.apply(&mut r.controls, r.status, packet, 0));
        }
        assert_eq!(r.controls, Controls::new());
    }

    #[cfg(feature = "browser")]
    #[test]
    fn playing_deck_is_protected_at_load_press() {
        use crate::browser::Command;

        let mut r = Rig::new();
        r.send([9, 0x90, 0, 127]);
        r.controls.decks[0].playing = true;
        r.send([9, 0x91, 13, 127]);
        r.send([9, 0x92, 13, 127]);
        assert_eq!(r.controls.browser.pop(), Some(Command::Playing(Deck::A)));
        assert_eq!(
            r.controls.browser.pop(),
            Some(Command::choose(Deck::B, Some(1)))
        );
        assert!(r.controls.decks[0].playing);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn browser_press_selects_and_load_buttons_address_their_own_decks() {
        use crate::browser::Command;

        let mut r = Rig::new();
        r.controls
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Select));
        r.send([9, 0x90, 0, 127]);
        assert!(r.controls.browser.open);
        assert_eq!(r.controls.browser.pop(), None);

        // Multiple messages may arrive in one BLE burst. Neither release
        // convention should duplicate a selection or send a second Back.
        for (status, key, expected) in [
            (0x90, 0, Command::Select),
            (0x93, 0, Command::Back),
            (0x91, 13, Command::choose(Deck::A, Some(1))),
            (0x92, 13, Command::choose(Deck::B, Some(1))),
        ] {
            r.send([9, status, key, 127]);
            for release in [[9, status, key, 0], [8, status & 0xef, key, 64]] {
                assert!(!r.surface.apply(&mut r.controls, r.status, release, 0));
            }
            assert_eq!(r.controls.browser.pop(), Some(expected));
            assert_eq!(r.controls.browser.pop(), None);
        }
        assert_eq!(r.controls.focus, 1);
        assert_eq!(r.controls.decks, Controls::new().decks);
    }

    #[test]
    fn deck_faders_leave_panel_selection_and_effect_edits_live() {
        let mut r = Rig::new();
        r.controls.apply(
            |b| b == Button::Fx,
            |_| false,
            |e| {
                i8::from(matches!(
                    e,
                    Encoder::Select | Encoder::Algorithm | Encoder::Knob4
                ))
            },
        );
        for (v, pitch, gain) in [
            (0, 80, 0),
            (63, 1, 50),
            (64, 0, 50),
            (65, -1, 51),
            (127, -80, 100),
        ] {
            r.send([11, 0xb1, 8, v]);
            r.send([11, 0xb2, 0, v]);
            assert_eq!(r.controls.decks[0].pitch, pitch);
            assert_eq!(r.controls.decks[1].gain, gain);
        }
        r.send([11, 0xb2, 8, 32]);
        r.send([11, 0xb1, 0, 127]);
        r.send([9, 0x91, 7, 127]);
        r.controls
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Algorithm));
        let [a, b] = r.controls.decks;
        assert_eq!(r.controls.focus, 0);
        assert_eq!(r.controls.fx.route, crate::controls::Route::B);
        assert_eq!((a.pitch, a.gain, a.playing), (-80, 100, true));
        assert_eq!((b.pitch, b.gain, b.playing), (40, 100, false));
        assert_eq!(
            (r.controls.fx.beat, b.amount),
            (crate::controls::Beat::Flanger, 2)
        );

        for (v, gains) in [
            (0, [128, 0]),
            (32, [128, 64]),
            (64, [128, 128]),
            (96, [63, 128]),
            (127, [0, 128]),
        ] {
            r.send([11, 0xb0, 0, v]);
            assert_eq!(r.controls.crossfader, v);
            assert_eq!(r.controls.decks.map(|d| d.cross), gains);
        }
    }

    #[test]
    fn cue_previews_latch_on_play_and_shift_rewinds_without_erasing_the_marker() {
        let mut r = Rig::new();
        let marker = (83_u64 << 32) | 123;
        r.status.positions[1] = marker;
        let down = [9, 0x92, 6, 127];
        let up = [8, 0x85, 6, 64];
        assert_eq!(r.leds()[11], [9, 0x92, 6, 0]);
        r.send(down);
        r.send(down);
        assert_eq!(r.leds()[11], [9, 0x92, 6, 127]);
        r.send(up);
        r.send(down);
        assert_eq!(r.leds()[10], [9, 0x92, 7, 127]);
        r.send(up);
        assert!(!r.controls.decks[1].playing);
        assert_eq!(r.controls.decks[1].seek, marker);
        r.send(down);
        r.send([9, 0x92, 7, 127]);
        r.send(up);
        assert!(r.controls.decks[1].playing);
        r.send([9, 0x95, 6, 127]);
        assert_eq!(r.controls.decks[1].seek, 0);
        assert!(!r.controls.decks[1].playing);
        r.status.positions[1] = 0;
        r.send([9, 0x92, 7, 127]);
        r.send(down);
        assert_eq!(r.controls.decks[1].seek, marker);
        assert!(!r.controls.decks[1].playing);
    }

    #[test]
    fn hot_cues_recall_the_full_head_and_update_only_the_addressed_led() {
        let mut r = Rig::new();
        let initial = r.leds();
        let marker = (127_u64 << 32) | 0x7654_3210;
        r.status.positions[0] = marker;
        r.send([9, 0x96, 7, 127]);
        r.send([9, 0x97, 0, 127]);
        assert!(r.controls.decks.iter().all(|d| !d.playing));
        r.status.positions[0] = 0;
        let mut expected = initial;
        expected[9] = [9, 0x96, 7, 127];
        expected[12] = [9, 0x97, 0, 127];
        assert_eq!(r.leds(), expected);

        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x96, 7, 127]);
        r.send([9, 0x91, 6, 0]);
        r.send([9, 0x96, 15, 127]);
        assert_eq!(r.controls.decks[0].seek, marker);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.leds()[9], [9, 0x96, 7, 0]);
        assert_eq!(r.leds()[12], [9, 0x97, 0, 127]);
    }

    #[test]
    fn platter_deltas_accumulate_and_rim_bends_release_across_clock_wrap() {
        let mut r = Rig::new();
        r.controls.decks[0].jog = i32::MAX;
        r.send([11, 0xb1, 9, 1]);
        assert_eq!(r.controls.decks[0].jog, i32::MIN);
        r.send([11, 0xb1, 10, 2]);
        r.send([11, 0xb4, 9, 127]);
        assert_eq!(r.controls.decks[0].jog, i32::MIN.wrapping_sub(8));
        r.send([9, 0x92, 7, 127]);
        r.send([9, 0x92, 8, 127]);
        r.send([11, 0xb2, 9, 127]);
        r.send([11, 0xb5, 10, 2]);
        r.send([9, 0x95, 8, 0]);
        let b = r.controls.decks[1];
        assert_eq!((b.jog, b.hold, b.playing), (31, false, true));

        let now = u32::MAX.wrapping_sub(3);
        assert!(
            r.surface
                .apply(&mut r.controls, r.status, [11, 0xb2, 9, 64], now)
        );
        for (elapsed, expected) in [(6, -40), (7, -34), (7, -34), (9, -22), (13, 0)] {
            r.surface.tick(&mut r.controls, now.wrapping_add(elapsed));
            assert_eq!(r.controls.decks[1].bend, expected);
        }
        assert_eq!(r.controls.decks[1].jog, 31);
    }

    #[test]
    fn a_gap_releases_touch_preview_and_bend_but_preserves_the_mix() {
        let mut r = Rig::new();
        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x91, 8, 127]);
        r.send([9, 0x92, 7, 127]);
        r.send([11, 0xb2, 9, 1]);
        r.send([11, 0xb2, 0, 64]);
        r.send([11, 0xb0, 0, 0]);
        assert_eq!(r.controls.decks[1].bend, 12);
        r.surface.release(&mut r.controls);
        let [a, b] = r.controls.decks;
        assert_eq!((a.hold, a.playing, b.playing), (false, false, true));
        assert_eq!((b.bend, b.gain), (0, 50));
        assert_eq!((r.controls.crossfader, a.cross, b.cross), (0, 128, 0));
        r.send([9, 0x91, 6, 127]);
        assert!(r.controls.decks[0].playing);
    }

    #[test]
    fn a_late_cue_release_respects_panel_rewind_and_play() {
        for stop in [Button::Rec, Button::Play] {
            let mut r = Rig::new();
            r.send([9, 0x91, 6, 127]);
            for button in [stop, Button::Play] {
                r.controls.apply(|b| b == button, |_| false, |_| 0);
                r.surface.tick(&mut r.controls, 0);
            }
            r.send([8, 0x81, 6, 0]);
            assert!(r.controls.decks[0].playing);
        }
    }
}
