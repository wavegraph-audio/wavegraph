//! Hercules DJControl Mix Ultra MIDI mapping.
//!
//! The addresses come from the [Mix Ultra mapping] published by openDJ.
//! A [hardware capture] also records the browse encoder and both Load buttons.
//! A [two-deck USB capture] documents the mode selectors, including the
//! shifted notes, and observed that only the active pad bank lit up.
//! The crossfader uses the seven-bit position in CC 0 on the master channel.
//!
//! [Mix Ultra mapping]: https://github.com/openwave-studio/opendj/blob/11954956bd23acab7854ac408a00c877f2a821de/res/controllers/Hercules%20DJControl%20Mix%20Ultra.midi.xml
//! [hardware capture]: https://community.hercules.com/community/djcontrol-mix-ultra/mixxx-midi-mapping/
//! [two-deck USB capture]: https://github.com/markoboskoauroville/djmantra_app/blob/61744091a6652799814989fa6b897ccfc5347e2d/testing/results/2026-10-08_mix-ultra.md

use core::fmt;
use wavegraph_core::midi::{MidiMessage, Note};

pub use crate::Jog;
use crate::{Control, Deck, EqBand};

mod panel;
pub use panel::{ButtonLights, Buttons, DeckButtons, FxPad, Input};

const SYNC: u8 = 0x05;
const CUE: u8 = 0x06;
const PLAY: u8 = 0x07;
const LOAD: u8 = 0x0d;
// The hardware capture linked above reports 91 11 7F on the left FX
// selector. The two deck channels use the same note assignments.
const FX: u8 = 0x11;
// In FX mode the top four pads use 0x20..=0x23 on the pad channels.
// Their low two bits are the zero-based slot within this row.
const FIRST_FX_PAD: u8 = 0x20;

/// The hardware pad banks that affect the host's button layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadMode {
    /// Recall or store hot cues.
    HotCue,
    /// Operate effects.
    Fx,
    /// LOOP, NEURAL MIX, or any secondary bank selected with SHIFT.
    Other,
}

/// Decode a pad mode selection on either deck, including reselection.
/// SHIFT changes the selector note on the same deck channel. A press on
/// an individual pad arrives on a different channel.
#[must_use]
pub const fn pad_mode_press(message: [u8; 3]) -> Option<(Deck, PadMode)> {
    let (deck, note) = match message {
        [0x91, note, 1..=127] => (Deck::A, note),
        [0x92, note, 1..=127] => (Deck::B, note),
        _ => return None,
    };
    let mode = match note {
        0x0f => PadMode::HotCue,
        FX => PadMode::Fx,
        // LOOP, NEURAL MIX, PITCH PLAY, BOUNCE LOOP, SLICER, SAMPLER.
        0x10 | 0x12..=0x16 => PadMode::Other,
        _ => return None,
    };
    Some((deck, mode))
}

/// Decode the release of the FX selector. Accept both Note On with zero
/// velocity and Note Off. Releasing the button leaves the mode selected.
#[must_use]
pub const fn fx_release(message: [u8; 3]) -> Option<Deck> {
    match message {
        [0x91, FX, 0] | [0x81, FX, 0..=127] => Some(Deck::A),
        [0x92, FX, 0] | [0x82, FX, 0..=127] => Some(Deck::B),
        _ => None,
    }
}

/// A complete Mix Ultra input message, formatted as hex bytes and its decoded gesture.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a>(pub &'a [u8]);

impl fmt::Display for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Print every byte, including releases, unmapped controls and SysEx.
        write!(f, "{:02X?}", self.0)?;
        let control = decode(self.0);
        if let Some(Control::Jog {
            deck,
            shifted,
            gesture,
        }) = control
        {
            write!(
                f,
                "  Deck {deck:?} {}jog ",
                if shifted { "Shift+" } else { "" }
            )?;
            return match gesture {
                Jog::Touch(true) => f.write_str("touch"),
                Jog::Touch(false) => f.write_str("release"),
                Jog::Ring(ticks) => write!(f, "ring {ticks:+}"),
                Jog::Top(ticks) => write!(f, "top {ticks:+}"),
            };
        }
        if let Some(action) = control {
            return write!(f, "  {action:?}");
        }
        if let [status, key @ 0..=127, value @ 0..=127] = *self.0 {
            let channel = (status & 15).saturating_add(1);
            match (status >> 4, value) {
                (8, _) | (9, 0) => return write!(f, "  Ch {channel} Note Off {key}"),
                (9, _) => return write!(f, "  Ch {channel} Note On {key} velocity {value}"),
                (11, _) => return write!(f, "  Ch {channel} CC {key} = {value}"),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Decode the deck, Shift layer and physical gesture for a jog-wheel message.
#[must_use]
pub fn decode_jog(message: &[u8]) -> Option<(Deck, bool, Jog)> {
    match decode(message)? {
        Control::Jog {
            deck,
            shifted,
            gesture,
        } => Some((deck, shifted, gesture)),
        _ => None,
    }
}

// Sign-extend a validated seven-bit relative encoder value.
fn signed_ticks(value: u8) -> i8 {
    i8::from_ne_bytes([value << 1]) >> 1
}

/// Map one complete MIDI 1.0 message to a DJ control.
///
/// Cue, hot cue pads, and platter touch report both edges.
/// Play, Stutter, Load, and Rewind act on press.
#[must_use]
pub fn decode(message: &[u8]) -> Option<Control> {
    let bytes: [u8; 3] = message.try_into().ok()?;
    let message = MidiMessage::decode(bytes)?;
    let (deck, shifted) = match bytes[0] & 0x0f {
        0 => {
            return match message {
                MidiMessage::Control(0, position) => Some(Control::Crossfader(position)),
                MidiMessage::Control(1, value @ 1..=127) => {
                    Some(Control::Browse(signed_ticks(value)))
                }
                _ => None,
            };
        }
        1 => (Deck::A, false),
        2 => (Deck::B, false),
        4 => (Deck::A, true),
        5 => (Deck::B, true),
        channel @ (6 | 7) => {
            // Notes 0..7 and 8..15 address the same eight physical pads.
            // Only the press selects an action. A release on either layer
            // ends the same gesture. Higher notes belong to other modes.
            let deck = if channel == 6 { Deck::A } else { Deck::B };
            return match message {
                MidiMessage::On(Note {
                    number: note @ 0..=15,
                    ..
                }) => Some(Control::HotCue {
                    deck,
                    slot: note & 7,
                    clear: note >= 8,
                }),
                MidiMessage::Off(note @ 0..=15) => Some(Control::HotCueRelease {
                    deck,
                    slot: note & 7,
                }),
                _ => None,
            };
        }
        _ => return None,
    };
    let jog = |gesture| Control::Jog {
        deck,
        shifted,
        gesture,
    };
    Some(match message {
        MidiMessage::On(Note { number: PLAY, .. }) if shifted => Control::Stutter(deck),
        MidiMessage::On(Note { number: PLAY, .. }) => Control::PlayPause(deck),
        MidiMessage::On(Note { number: FX, .. }) if !shifted => Control::Fx(deck),
        MidiMessage::On(Note { number: LOAD, .. }) if !shifted => Control::Load(deck),
        MidiMessage::On(Note { number: CUE, .. }) if shifted => Control::Rewind(deck),
        MidiMessage::On(Note { number: CUE, .. }) => Control::Cue(deck, true),
        // Shift can change between a press and its release.
        MidiMessage::Off(CUE) => Control::Cue(deck, false),
        MidiMessage::On(Note { number: 0x08, .. }) => jog(Jog::Touch(true)),
        MidiMessage::Off(0x08) => jog(Jog::Touch(false)),
        MidiMessage::Control(0x09, value) => jog(Jog::Ring(signed_ticks(value))),
        MidiMessage::Control(0x0a, value) => jog(Jog::Top(signed_ticks(value))),
        // Use the coarse seven-bit CCs once per move. Ignore the paired
        // fine values at CC+32 and the separate Shift layer (e.g. gain).
        MidiMessage::Control(0, value) if !shifted => Control::Volume(deck, value),
        MidiMessage::Control(1, value) if !shifted => Control::Filter(deck, value),
        MidiMessage::Control(2, value) if !shifted => Control::Eq(deck, EqBand::Low, value),
        MidiMessage::Control(3, value) if !shifted => Control::Eq(deck, EqBand::Mid, value),
        MidiMessage::Control(4, value) if !shifted => Control::Eq(deck, EqBand::High, value),
        MidiMessage::Control(8, value) if !shifted => Control::Tempo(deck, value),
        _ => return None,
    })
}

/// Decode one unshifted SYNC press for hosts that support tempo matching.
/// Releases and the Shift layer must never toggle the link.
#[must_use]
pub const fn sync_press(message: [u8; 3]) -> Option<Deck> {
    match message {
        [0x91, SYNC, 1..=127] => Some(Deck::A),
        [0x92, SYNC, 1..=127] => Some(Deck::B),
        _ => None,
    }
}

/// Encode a deck's SYNC lamp on the same note as its button.
#[must_use]
pub const fn sync_led(deck: Deck, enabled: bool) -> [u8; 3] {
    led(deck, SYNC, enabled)
}

/// Encode the on/off state of a deck's Play LED as one MIDI message.
#[must_use]
pub const fn play_led(deck: Deck, playing: bool) -> [u8; 3] {
    led(deck, PLAY, playing)
}

/// Encode the on/off state of a deck's Cue LED.
#[must_use]
pub const fn cue_led(deck: Deck, cued: bool) -> [u8; 3] {
    led(deck, CUE, cued)
}

/// Encode the original FX mode selector message on deck note 0x11.
/// The controller owns this mode lamp. Use [`fx_pad_led`] to show
/// application state while the deck is in FX mode.
#[must_use]
pub const fn fx_led(deck: Deck, enabled: bool) -> [u8; 3] {
    led(deck, FX, enabled)
}

/// Decode an unshifted press on the top row in FX mode.
/// Slots run from 0 to 3. Releases and other pad banks are ignored.
#[must_use]
pub const fn fx_pad_press(message: [u8; 3]) -> Option<(Deck, u8)> {
    match message {
        [0x96, note @ FIRST_FX_PAD..=0x23, 1..=127] => Some((Deck::A, note & 3)),
        [0x97, note @ FIRST_FX_PAD..=0x23, 1..=127] => Some((Deck::B, note & 3)),
        _ => None,
    }
}

/// Light a top-row FX pad, returning `None` for slots outside 0 to 3.
#[must_use]
pub const fn fx_pad_led(deck: Deck, slot: u8, on: bool) -> Option<[u8; 3]> {
    if slot >= 4 {
        return None;
    }
    Some(pad_led(deck, FIRST_FX_PAD | slot, on))
}

/// Encode a hot cue pad LED on its dedicated pad channel. Slots are zero-based.
#[must_use]
pub const fn hot_cue_led(deck: Deck, slot: u8, occupied: bool) -> Option<[u8; 3]> {
    if slot >= 8 {
        return None;
    }
    Some(pad_led(deck, slot, occupied))
}

const fn pad_led(deck: Deck, note: u8, on: bool) -> [u8; 3] {
    let status = match deck {
        Deck::A => 0x96,
        Deck::B => 0x97,
    };
    [status, note, if on { 127 } else { 0 }]
}

const fn led(deck: Deck, note: u8, on: bool) -> [u8; 3] {
    let status = match deck {
        Deck::A => 0x91,
        Deck::B => 0x92,
    };
    [status, note, if on { 127 } else { 0 }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_presses_and_ignores_releases() {
        for (deck, channel, shifted) in [(Deck::A, 1, 4), (Deck::B, 2, 5)] {
            for (play_channel, action) in [
                (channel, Control::PlayPause(deck)),
                (shifted, Control::Stutter(deck)),
            ] {
                assert_eq!(decode(&[0x90 | play_channel, 7, 127]), Some(action));
                assert_eq!(decode(&[0x90 | play_channel, 7, 0]), None);
                assert_eq!(decode(&[0x80 | play_channel, 7, 64]), None);
            }
            assert_eq!(
                decode(&[0x90 | channel, 13, 127]),
                Some(Control::Load(deck))
            );
            assert_eq!(decode(&[0x90 | channel, 13, 0]), None);
            assert_eq!(fx_led(deck, true), [0x90 | channel, 0x11, 127]);
            assert_eq!(fx_led(deck, false), [0x90 | channel, 0x11, 0]);
            assert_eq!(decode(&fx_led(deck, true)), Some(Control::Fx(deck)));
            assert_eq!(decode(&fx_led(deck, false)), None);
            assert_eq!(decode(&[0x90 | shifted, FX, 127]), None);
        }
    }

    #[test]
    fn mode_selectors_share_deck_channels_across_shift_layers() {
        for (deck, on, off) in [(Deck::A, 0x91, 0x81), (Deck::B, 0x92, 0x82)] {
            for note in 0x0f..=0x16 {
                let mode = match note {
                    0x0f => PadMode::HotCue,
                    0x11 => PadMode::Fx,
                    _ => PadMode::Other,
                };
                for velocity in [1, 127] {
                    let press = [on, note, velocity];
                    assert_eq!(pad_mode_press(press), Some((deck, mode)));
                    assert_eq!(fx_release(press), None);
                }
                for release in [[on, note, 0], [off, note, 0], [off, note, 127]] {
                    assert_eq!(pad_mode_press(release), None);
                    assert_eq!(fx_release(release), (note == 0x11).then_some(deck));
                }
            }
            assert_eq!(pad_mode_press([on, 0x0e, 127]), None);
            assert_eq!(pad_mode_press([on, 0x17, 127]), None);
            assert_eq!(pad_mode_press([on, 0x11, 128]), None);
            assert_eq!(fx_release([off, 0x11, 128]), None);
        }
        for status in [0x90, 0x93, 0x94, 0x95, 0x96, 0x97] {
            assert_eq!(pad_mode_press([status, 0x11, 127]), None);
            assert_eq!(fx_release([status, 0x11, 0]), None);
        }
    }

    #[test]
    fn fx_pads_are_independent_of_the_mode_selector() {
        for (deck, status) in [(Deck::A, 0x96), (Deck::B, 0x97)] {
            for (slot, note) in [(0, 0x20), (1, 0x21), (2, 0x22), (3, 0x23)] {
                assert_eq!(fx_pad_led(deck, slot, true), Some([status, note, 127]));
                assert_eq!(fx_pad_led(deck, slot, false), Some([status, note, 0]));
                for velocity in [1, 127] {
                    let press = [status, note, velocity];
                    assert_eq!(fx_pad_press(press), Some((deck, slot)));
                    assert_eq!(decode(&press), None);
                }
                assert_eq!(fx_pad_press([status, note, 0]), None);
                assert_eq!(fx_pad_press([status & 0xef, note, 64]), None);
                assert_eq!(fx_pad_press([status, note, 128]), None);
                assert_eq!(fx_pad_press([0x91, note, 127]), None);
            }
            for note in [0, 0x11, 0x1f, 0x24, 0x28, 0x7f] {
                assert_eq!(fx_pad_press([status, note, 127]), None);
            }
            assert_eq!(fx_pad_press(fx_led(deck, true)), None);
            assert_eq!(fx_pad_led(deck, 4, true), None);
            assert_eq!(fx_pad_led(deck, u8::MAX, false), None);
        }
    }

    #[test]
    fn sync_is_an_unshifted_press_and_has_one_lamp_per_deck() {
        for (deck, status, shift) in [(Deck::A, 0x91, 0x94), (Deck::B, 0x92, 0x95)] {
            assert_eq!(sync_led(deck, true), [status, 5, 127]);
            assert_eq!(sync_led(deck, false), [status, 5, 0]);
            for velocity in [1, 127] {
                assert_eq!(sync_press([status, 5, velocity]), Some(deck));
                assert_eq!(sync_press([shift, 5, velocity]), None);
            }
            assert_eq!(sync_press([status, 5, 0]), None);
            assert_eq!(sync_press([status & 0xef, 5, 64]), None);
            assert_eq!(sync_press([status, 5, 128]), None);
        }
    }

    #[test]
    fn master_fader_and_signed_browse() {
        assert_eq!(decode(&[0xb0, 0, 0]), Some(Control::Crossfader(0)));
        assert_eq!(decode(&[0xb0, 0, 127]), Some(Control::Crossfader(127)));
        for (wire, detents) in [(1, 1), (2, 2), (63, 63), (64, -64), (126, -2), (127, -1)] {
            assert_eq!(decode(&[0xb0, 1, wire]), Some(Control::Browse(detents)));
        }
        assert_eq!(decode(&[0xb0, 1, 0]), None);
    }

    #[test]
    fn channel_knobs_ignore_fine_values_and_shifted_gain() {
        for (deck, channel, shift) in [(Deck::A, 0xb1, 0xb4), (Deck::B, 0xb2, 0xb5)] {
            for value in [0, 63, 64, 127] {
                for (cc, action) in [
                    (1, Control::Filter(deck, value)),
                    (2, Control::Eq(deck, EqBand::Low, value)),
                    (3, Control::Eq(deck, EqBand::Mid, value)),
                    (4, Control::Eq(deck, EqBand::High, value)),
                ] {
                    assert_eq!(decode(&[channel, cc, value]), Some(action));
                    assert_eq!(decode(&[channel, cc + 32, value]), None);
                    assert_eq!(decode(&[shift, cc, value]), None);
                }
            }
        }
    }

    #[test]
    fn both_decks_route_cue_edges_jogs_and_faders() {
        for (deck, channel, shift) in [(Deck::A, 1, 4), (Deck::B, 2, 5)] {
            for value in [0, 63, 64, 127] {
                assert_eq!(
                    decode(&[0xb0 | channel, 0, value]),
                    Some(Control::Volume(deck, value))
                );
                assert_eq!(
                    decode(&[0xb0 | channel, 8, value]),
                    Some(Control::Tempo(deck, value))
                );
            }
            assert_eq!(
                decode(&[0x90 | channel, 6, 127]),
                Some(Control::Cue(deck, true))
            );
            assert_eq!(decode(&[0x90 | shift, 6, 127]), Some(Control::Rewind(deck)));
            for ch in [channel, shift] {
                assert_eq!(decode(&[0x90 | ch, 6, 0]), Some(Control::Cue(deck, false)));
                assert_eq!(decode(&[0x80 | ch, 6, 31]), Some(Control::Cue(deck, false)));
                for (status, key, value, gesture) in [
                    (0x90, 8, 127, Jog::Touch(true)),
                    (0x80, 8, 64, Jog::Touch(false)),
                    (0x90, 8, 0, Jog::Touch(false)),
                    (0xb0, 9, 1, Jog::Ring(1)),
                    (0xb0, 9, 127, Jog::Ring(-1)),
                    (0xb0, 10, 2, Jog::Top(2)),
                    (0xb0, 10, 64, Jog::Top(-64)),
                ] {
                    assert_eq!(
                        decode(&[status | ch, key, value]),
                        Some(Control::Jog {
                            deck,
                            shifted: ch == shift,
                            gesture,
                        })
                    );
                }
            }
            assert_eq!(cue_led(deck, true), [0x90 | channel, 6, 127]);
            assert_eq!(cue_led(deck, false), [0x90 | channel, 6, 0]);
        }
    }

    #[test]
    fn ignores_unmapped_and_malformed_messages() {
        for message in [
            &[0xb3, 0, 64][..], // Unassigned channel with the same CC.
            &[0x90, 7, 127],    // Master channel.
            &[0x91, 7, 0x80],   // Invalid velocity.
            &[0x91, 7],         // Truncated.
            &[0x91, 7, 127, 0], // Extra byte.
        ] {
            assert_eq!(decode(message), None);
        }
    }

    #[test]
    fn sends_play_light_on_the_deck_channel() {
        for (deck, status) in [(Deck::A, 0x91), (Deck::B, 0x92)] {
            assert_eq!(play_led(deck, true), [status, 7, 127]);
            assert_eq!(play_led(deck, false), [status, 7, 0]);
        }
    }

    #[test]
    fn hot_cue_pads_and_feedback_use_the_dedicated_mode_addresses() {
        for (deck, status) in [(Deck::A, 0x96), (Deck::B, 0x97)] {
            for slot in 0..8 {
                for (note, clear) in [(slot, false), (slot + 8, true)] {
                    assert_eq!(
                        decode(&[status, note, 1]),
                        Some(Control::HotCue { deck, slot, clear })
                    );
                    let release = Some(Control::HotCueRelease { deck, slot });
                    assert_eq!(decode(&[status, note, 0]), release);
                    assert_eq!(decode(&[status - 16, note, 127]), release);
                }
                assert_eq!(hot_cue_led(deck, slot, true), Some([status, slot, 127]));
                assert_eq!(hot_cue_led(deck, slot, false), Some([status, slot, 0]));
            }
            assert_eq!(decode(&[status, 0x10, 127]), None); // Loop mode.
            assert_eq!(decode(&[status, 0x10, 0]), None);
            assert_eq!(decode(&[status - 16, 0x10, 127]), None);
            assert_eq!(hot_cue_led(deck, 8, true), None);
        }
    }
}
#[cfg(test)]
mod message_tests {
    use super::*;
    extern crate alloc;
    use alloc::string::ToString as _;

    #[test]
    fn displays_raw_traffic_and_jog_gestures() {
        for (bytes, line) in [
            (&[0xb1, 9, 1][..], "[B1, 09, 01]  Deck A jog ring +1"),
            (&[0xb5, 10, 127], "[B5, 0A, 7F]  Deck B Shift+jog top -1"),
            (&[0x92, 8, 127], "[92, 08, 7F]  Deck B jog touch"),
            (&[0x92, 8, 0], "[92, 08, 00]  Deck B jog release"),
            (&[0x91, 7, 127], "[91, 07, 7F]  PlayPause(A)"),
            (&[0x81, 7, 64], "[81, 07, 40]  Ch 2 Note Off 7"),
            (&[0xb0, 99, 17], "[B0, 63, 11]  Ch 1 CC 99 = 17"),
            (&[0xf0, 0x7d, 0x01, 0xf7], "[F0, 7D, 01, F7]"),
            (&[0xf8], "[F8]"),
        ] {
            assert_eq!(Message(bytes).to_string(), line);
        }
    }
}
