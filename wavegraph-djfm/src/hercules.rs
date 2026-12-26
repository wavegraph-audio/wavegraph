//! DJControl Mix Ultra gestures for the two decks.
//!
//! CPU0 applies packets in arrival order, independent of the panel's focus
//! and effect bank. Markers use the last audible source positions. Wheel
//! motion accumulates between render blocks, so a burst preserves every turn.

use crate::{
    Status,
    controls::{Controls, Route, Settings},
};
use wavegraph_controller::{Control, Deck, Jog, mix_ultra, usb_midi};
use wavegraph_dj_core::{Jump, Key, tempo};

#[derive(Default)]
pub(crate) struct Surface {
    strips: [Strip; 2],
}

#[derive(Default)]
struct Strip {
    rim_at: u32,
    /// Last physical tempo value, in the same units as Settings.pitch.
    fader: Option<i16>,
    /// A short dark interval acknowledges a retrigger on an occupied pad.
    flash: Option<(u8, u32)>,
}

fn position(d: &Settings, status: &Status, i: usize) -> u64 {
    // Several MIDI events can arrive in one radio poll. Until the new
    // block reaches the DAC, never stamp a pad with the old track's head.
    if status.revisions[i] == d.cue {
        status.positions[i]
    } else {
        d.seek
    }
}

fn jump(d: &mut Settings, action: Option<Jump>) {
    if let Some(j) = action {
        d.jump(j.target);
        d.playing = j.playing;
        d.bend = 0;
    }
}

impl Strip {
    fn tempo(&mut self, d: &mut Settings, value: u8, synced: bool) {
        let next = tempo(value, 80);
        // Remember movement even while the link owns both tempos. A
        // crossing during sync must not count as pickup after unlinking.
        let previous = self.fader.replace(next).unwrap_or(next);

        // A knob edit or reconnect can leave the fader on the wrong
        // side of the active tempo. Accept either an exact match or a
        // crossing so a skipped MIDI step cannot make pickup impossible.
        if !synced && (previous.min(next)..=previous.max(next)).contains(&d.pitch) {
            d.pitch = next;
        }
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
        if self
            .flash
            .is_some_and(|(_, start)| now.wrapping_sub(start) >= 8)
        {
            self.flash = None;
        }
        // The rim bends only for the lifetime of a packet burst.
        // Unlike the platter top there is no inertial release ramp.
        if !d.playing || now.wrapping_sub(self.rim_at) >= 6 {
            d.bend = 0;
        }
    }
}

/// One revolution at 33 1/3 rpm takes 1.8 s. At 50x search speed,
/// 248 signed ticks span 90 seconds of source audio. Round the signed
/// distance once per packet and clamp it to known track boundaries.
#[cfg(feature = "browser")]
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Signed seven-bit counts, at most 48 kHz."
)]
fn search(head: u64, ticks: i8, frames: u32, rate48: bool) -> u64 {
    let rate = if rate48 { 48_000 } else { 44_100 };
    let distance = (i64::from(ticks.unsigned_abs()) * rate * 90 + 124) / 248;
    let end = frames.checked_sub(1).unwrap_or(u32::MAX);
    head.saturating_add_signed(distance * i64::from(ticks.signum()))
        .min(u64::from(end))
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
        if let Some(deck) = mix_ultra::sync_press(message) {
            controls.toggle_sync(deck.index());
            return true;
        }
        let Some(control) = mix_ultra::decode(&message) else {
            return false;
        };
        let decks = &mut controls.decks;
        match control {
            Control::PlayPause(deck)
            | Control::Stutter(deck)
            | Control::Cue(deck, _)
            | Control::Rewind(deck)
            | Control::HotCue { deck, .. }
            | Control::HotCueRelease { deck, .. }
            | Control::Jog { deck, .. } => {
                let i = deck.index();
                let d = &mut decks[i];
                if !d.loaded()
                    && !matches!(
                        control,
                        Control::Jog {
                            gesture: Jog::Touch(false),
                            ..
                        }
                    )
                {
                    return true;
                }
                let at = position(d, &status, i);
                let cues = &mut controls.cues[i];
                let strip = &mut self.strips[i];
                let action = match control {
                    Control::PlayPause(_) => {
                        d.playing = cues.play(d.playing);
                        d.bend = 0;
                        None
                    }
                    Control::Cue(_, true) => cues.press(Key::Master, d.playing, at),
                    Control::Cue(_, false) => cues.release(Key::Master),
                    Control::Stutter(_) => {
                        cues.cancel();
                        Some(Jump {
                            target: cues.master().unwrap_or(0),
                            playing: true,
                        })
                    }
                    Control::Rewind(_) => {
                        cues.cancel();
                        Some(Jump {
                            target: 0,
                            playing: false,
                        })
                    }
                    Control::HotCue {
                        slot, clear: true, ..
                    } => {
                        strip.flash = None;
                        cues.clear(slot)
                    }
                    Control::HotCue { slot, .. } => {
                        let recall = cues.press(Key::Pad(slot), d.playing, at);
                        if recall.is_some() {
                            strip.flash = Some((slot, now));
                        }
                        recall
                    }
                    Control::HotCueRelease { slot, .. } => cues.release(Key::Pad(slot)),
                    #[cfg(feature = "browser")]
                    Control::Jog {
                        shifted: true,
                        gesture: Jog::Ring(n) | Jog::Top(n),
                        ..
                    } if d.usb && n != 0 => {
                        let (frames, rate48) = crate::stream::bounds(i);
                        let target = search(at, n, frames, rate48);
                        (target != at).then_some(Jump {
                            target,
                            playing: d.playing,
                        })
                    }
                    Control::Jog {
                        gesture, shifted, ..
                    } => {
                        strip.jog(d, shifted, gesture, now);
                        None
                    }
                    _ => unreachable!(),
                };
                jump(d, action);
            }
            Control::Fx(deck) => {
                let route = if deck == Deck::A { Route::A } else { Route::B };
                controls.fx.enabled = !controls.fx.enabled || controls.fx.route != route;
                controls.fx.route = route;
            }
            Control::Tempo(deck, value) => {
                let synced = controls.sync_active();
                self.strips[deck.index()].tempo(&mut controls.decks[deck.index()], value, synced)
            }
            Control::Eq(deck, band, value) => {
                decks[deck.index()].eq[band.index()] =
                    scale(value, 127, 24).cast_signed().saturating_sub(12);
            }
            Control::Filter(deck, value) => {
                let d = &mut decks[deck.index()];
                // The center detent must be dry even though the two
                // halves have different lengths.
                let knob = if value <= 64 {
                    scale(64_u8.saturating_sub(value), 64, 50)
                        .cast_signed()
                        .saturating_neg()
                } else {
                    scale(value.saturating_sub(64), 63, 50).cast_signed()
                };
                if d.channel == crate::controls::Channel::Filter {
                    d.amount = knob;
                } else {
                    d.filter = knob;
                }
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
        for ((strip, d), cues) in self
            .strips
            .iter_mut()
            .zip(&mut controls.decks)
            .zip(&mut controls.cues)
        {
            if !d.playing {
                cues.cancel();
            }
            strip.tick(d, now);
        }
    }

    /// A gap can swallow both releases and fader movements. Restore
    /// held previews and require pickup again, preserving the mix.
    pub(crate) fn release(&mut self, controls: &mut Controls) {
        for ((strip, d), cues) in self
            .strips
            .iter_mut()
            .zip(&mut controls.decks)
            .zip(&mut controls.cues)
        {
            let release = cues.disconnect();
            if d.playing {
                jump(d, release);
            }
            *strip = Strip::default();
            d.hold = false;
            d.jog_ms = None;
            d.bend = 0;
        }
    }

    /// The two decks share one 100 Hz clock. PLAY makes two complete
    /// cycles per second and CUE makes four. Split the latter's 25 ticks
    /// into 12 dark and 13 lit ticks without drifting out of phase.
    pub(crate) fn leds(&self, controls: &Controls, status: Status) -> [[u8; 4]; LAMPS] {
        let packet = |msg| usb_midi::encode(0, msg).expect("Mix Ultra LED");
        let mut packets = [[0; 4]; LAMPS];
        let slow = status.ticks % 50 < 25;
        let fast = status.ticks % 25 < 13;
        // Group the two SYNC lamps after the independent strip lamps.
        // Both light from the same link, regardless of panel focus.
        let (rows, sync) = packets.as_chunks_mut::<STRIP_LAMPS>();
        let linked = controls.sync_active();
        for (deck, row) in [Deck::A, Deck::B].into_iter().zip(rows) {
            let i = deck.index();
            sync[i] = packet(mix_ultra::sync_led(deck, linked));
            let d = &controls.decks[i];
            let cues = &controls.cues[i];
            let loaded = d.loaded();
            let rolling = d.playing && !cues.previewing();
            let cued = if d.playing {
                cues.master().is_some()
            } else {
                cues.master() == Some(position(d, &status, i)) || fast
            };
            row[0] = packet(mix_ultra::play_led(deck, loaded && (rolling || slow)));
            row[1] = packet(mix_ultra::cue_led(deck, loaded && cued));
            for (slot, led) in (0..8).zip(&mut row[2..10]) {
                let on = loaded
                    && cues.hot(slot).is_some()
                    && !self.strips[i].flash.is_some_and(|(n, _)| n == slot);
                *led = packet(mix_ultra::hot_cue_led(deck, slot, on).expect("pad A-H"));
            }
            let routed = matches!(
                (deck, controls.fx.route),
                (Deck::A, Route::A) | (Deck::B, Route::B)
            );
            row[10] = packet(mix_ultra::fx_led(deck, controls.fx.enabled && routed));
        }
        packets
    }
}

const STRIP_LAMPS: usize = 2 + 8 + 1;
pub(crate) const LAMPS: usize = 2 * STRIP_LAMPS + 2;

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

        fn leds(&self) -> [[u8; 4]; LAMPS] {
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
            .apply(|_| false, |_| false, |e| i8::from(e == Encoder::Presets));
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
        r.send([11, 0xb1, 8, 64]);
        r.send([11, 0xb2, 8, 64]);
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
        assert_eq!(r.controls.fx.route, Route::B);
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
        r.status.ticks = 18;
        assert_eq!(r.leds()[12], [9, 0x92, 6, 0]);
        r.send(down);
        r.send(down);
        assert_eq!(r.leds()[12], [9, 0x92, 6, 127]);
        r.send(up);
        r.send(down);
        assert_eq!(r.leds()[11], [9, 0x92, 7, 127]);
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
        r.send([8, 0x86, 7, 64]);
        r.send([9, 0x97, 0, 0]);
        assert!(r.controls.decks.iter().all(|d| !d.playing));
        r.status.positions[0] = 0;
        let mut expected = initial;
        expected[9] = [9, 0x96, 7, 127];
        expected[13] = [9, 0x97, 0, 127];
        assert_eq!(r.leds(), expected);

        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x96, 7, 127]);
        r.send([9, 0x91, 6, 0]);
        assert_eq!(r.leds()[9][3], 0);
        r.surface.tick(&mut r.controls, 8);
        assert_eq!(r.leds()[9][3], 127);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x96, 7, 0]);
        r.send([9, 0x96, 15, 127]);
        assert_eq!(r.controls.decks[0].seek, marker);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.leds()[9], [9, 0x96, 7, 0]);
        assert_eq!(r.leds()[13], [9, 0x97, 0, 127]);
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
        for (elapsed, expected) in [(5, -40), (6, 0), (7, 0)] {
            r.surface.tick(&mut r.controls, now.wrapping_add(elapsed));
            assert_eq!(r.controls.decks[1].bend, expected);
        }
        assert_eq!(r.controls.decks[1].jog, 31);
    }

    #[test]
    fn a_gap_releases_touch_preview_and_bend_but_preserves_the_mix() {
        let mut r = Rig::new();
        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x91, 6, 0]);
        r.send([9, 0x91, 6, 127]);
        assert!(r.controls.decks[0].playing);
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
        for buttons in [&[Button::Rec, Button::Play][..], &[Button::Play]] {
            let mut r = Rig::new();
            r.send([9, 0x91, 6, 127]);
            r.send([9, 0x91, 6, 0]);
            r.send([9, 0x91, 6, 127]);
            assert!(r.controls.cues[0].previewing());
            for button in buttons {
                r.controls.apply(|b| b == *button, |_| false, |_| 0);
                r.surface.tick(&mut r.controls, 0);
            }
            r.send([8, 0x81, 6, 0]);
            assert!(r.controls.decks[0].playing);
        }
    }

    #[test]
    fn tempo_waits_for_pickup_after_panel_changes_and_gaps() {
        let mut r = Rig::new();
        r.send([11, 0xb1, 8, 2]);
        assert_eq!(r.controls.decks[0].pitch, 0);
        r.send([11, 0xb1, 8, 66]);
        assert_eq!(r.controls.decks[0].pitch, -3);
        r.controls.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Knob1 { 13 } else { 0 },
        );
        r.send([11, 0xb1, 8, 60]);
        assert_eq!(r.controls.decks[0].pitch, 10);
        r.send([11, 0xb1, 8, 55]);
        assert_eq!(r.controls.decks[0].pitch, 11);
        r.surface.release(&mut r.controls);
        r.send([11, 0xb1, 8, 127]);
        assert_eq!(r.controls.decks[0].pitch, 11);
    }

    #[test]
    fn sync_uses_the_pressed_strip_and_waits_for_both_faders_to_pick_up_again() {
        let mut r = Rig::new();
        for channel in [0xb1, 0xb2] {
            r.send([11, channel, 8, 64]);
        }
        r.send([11, 0xb1, 8, 32]);
        r.send([11, 0xb2, 8, 80]);
        let rates = |r: &Rig| r.controls.decks.map(|d| d.tempo_rate());
        assert_eq!(rates(&r), [1040, 980]);

        // B follows A without selecting B. Both faders cross their old
        // positions while disabled and end up on the opposite sides.
        r.send([9, 0x92, 5, 127]);
        assert_eq!(r.controls.focus, 0);
        assert_eq!(rates(&r), [1040; 2]);
        r.send([11, 0xb1, 8, 127]);
        r.send([11, 0xb2, 8, 0]);
        assert_eq!(rates(&r), [1040; 2]);

        // Either press can unlink. Small movements on the wrong side
        // must not jump the mix as soon as the link drops.
        r.send([9, 0x91, 5, 127]);
        assert_eq!(rates(&r), [1040, 980]);
        r.send([11, 0xb1, 8, 120]);
        r.send([11, 0xb2, 8, 4]);
        assert_eq!(rates(&r), [1040, 980]);
        r.send([11, 0xb1, 8, 31]);
        r.send([11, 0xb2, 8, 82]);
        assert_eq!(rates(&r), [1041, 977]);
    }

    #[test]
    fn mixer_knobs_and_shared_fx_follow_the_physical_strip() {
        let mut r = Rig::new();
        let fx = r.controls.fx;
        for (cc, value) in [(2, 127), (3, 0), (4, 64), (1, 0)] {
            r.send([11, 0xb2, cc, value]);
        }
        assert_eq!(r.controls.decks[1].eq, [12, -12, 0]);
        assert_eq!(r.controls.decks[1].amount, -50);
        assert_eq!(r.controls.decks[0], Controls::new().decks[0]);
        r.send([11, 0xb2, 1, 64]);
        assert_eq!(r.controls.decks[1].amount, 0);
        r.controls.decks[1].channel = crate::controls::Channel::Reverb;
        r.controls.decks[1].amount = 73;
        r.send([11, 0xb2, 1, 127]);
        assert_eq!(
            (r.controls.decks[1].filter, r.controls.decks[1].amount),
            (50, 73)
        );
        for (ch, route, lamps) in [
            (0x91, Route::A, [127, 0]),
            (0x92, Route::B, [0, 127]),
            (0x92, Route::B, [0, 0]),
        ] {
            r.send([9, ch, 0x11, 127]);
            assert_eq!(r.controls.fx.route, route);
            assert_eq!(r.controls.fx.enabled, lamps != [0, 0]);
            assert_eq!([r.leds()[10][3], r.leds()[21][3]], lamps);
            assert_eq!(r.controls.fx.beat, fx.beat);
            assert_eq!(r.controls.focus, 0);
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn usb_cue_points_are_owned_by_the_loaded_track() {
        use crate::stream::State;
        let mut r = Rig::new();
        r.controls.decks[0].usb = true;
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [0, 0]);
        r.send([9, 0x96, 1, 127]);
        assert_eq!(r.controls.cues[0].hot(1), None);
        assert!(r.controls.load_usb(0));
        r.controls.decks[0].usb_audio = State::Ready;
        r.status.revisions[0] = r.controls.decks[0].cue;
        r.status.positions[0] = 123_456;
        r.send([9, 0x96, 1, 127]);
        r.send([9, 0x96, 1, 0]);
        assert!(!r.controls.decks[0].playing);
        r.status.positions[0] = 987_654;
        r.send([9, 0x96, 1, 127]);
        assert_eq!(r.controls.decks[0].seek, 123_456);
        assert!(r.controls.decks[0].playing);
        assert!(!r.controls.load_usb(0));
        r.status.ticks = 32;
        assert_eq!(r.leds()[0][3], 0);
        r.send([8, 0x86, 1, 48]);
        assert!(!r.controls.decks[0].playing);
        assert_eq!(r.controls.decks[0].seek, 123_456);
        r.send([9, 0x96, 1, 127]);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x96, 1, 0]);
        assert!(r.controls.decks[0].playing);
        assert_eq!(r.leds()[0][3], 127);
        r.send([9, 0x96, 1, 127]);
        r.send([9, 0x96, 1, 0]);
        assert!(r.controls.decks[0].playing);
        r.send([9, 0x91, 6, 127]);
        assert_eq!(r.controls.decks[0].seek, 0);
        assert!(r.controls.load_usb(0));
        assert_eq!(r.controls.cues[0].hot(1), None);
    }

    #[cfg(feature = "browser")]
    #[test]
    fn shifted_search_covers_ninety_seconds_and_clamps_at_both_ends() {
        for (rate48, span) in [(false, 3_969_000), (true, 4_320_000)] {
            let mut frame = 0;
            for _ in 0..4 {
                frame = search(frame, 62, 0, rate48);
            }
            assert_eq!(frame, span);
            assert_eq!(search(5, -1, 0, rate48), 0);
            assert_eq!(search(5, 1, 25, rate48), 24);
        }
    }

    #[test]
    fn transport_lamps_share_phase_and_follow_play_intent() {
        let mut r = Rig::new();
        for tick in 0..100 {
            r.status.ticks = tick;
            let lamps = r.leds();
            for i in [0, 11] {
                assert_eq!(lamps[i][3] != 0, tick % 50 < 25);
                assert_eq!(lamps[i + 1][3] != 0, tick % 25 < 13);
            }
        }
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x91, 8, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [127, 0]);
        r.send([9, 0x91, 8, 0]);
        r.send([9, 0x91, 7, 127]);
        r.send([9, 0x91, 6, 127]);
        r.send([9, 0x91, 6, 0]);
        r.send([9, 0x91, 6, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [0, 127]);
        r.send([9, 0x91, 7, 127]);
        assert_eq!([r.leds()[0][3], r.leds()[1][3]], [127, 127]);
    }
}
