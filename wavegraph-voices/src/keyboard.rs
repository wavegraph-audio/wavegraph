//! Held-key priority and voicing for four-voice instruments.
//!
//! Feed a [`KeyEvent`] to [`Keyboard::apply`] just before its audio frame.
//! Apply the resulting [`KeyAction`] before reading the next event, even if
//! it has the same timestamp. Each instrument owns its voice allocation,
//! envelope state, and pitch updates.

use wavegraph_core::{Tuning, midi::Note};

mod chord;
pub use chord::Chord;

/// Assignment of four oscillators to held notes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VoiceMode {
    /// Each key takes one voice with the instrument's usual stealing policy.
    #[default]
    Poly,
    /// Play a chord from the most recent held key.
    Chord(Chord),
    /// Stack four detuned oscillators on the most recent held key.
    Unison,
    /// Scale the unison spread from 0 (in tune) to 100 (twice the usual
    /// width). A value of 50 reproduces [`Self::Unison`]. Larger values
    /// than 100 saturate at 100.
    Spread(u8),
}

impl VoiceMode {
    /// The unison spread as a percentage of its full range, when selected.
    #[must_use]
    pub fn spread(self) -> Option<u8> {
        match self {
            Self::Unison => Some(50),
            Self::Spread(width) => Some(width.min(100)),
            Self::Poly | Self::Chord(_) => None,
        }
    }

    /// Whether all four voices follow one pitch, including exact unison.
    #[must_use]
    pub const fn is_unison(self) -> bool {
        matches!(self, Self::Unison | Self::Spread(_))
    }
}

/// Number of held keys and sounding slots on a [`Keyboard`].
pub const POLYPHONY: usize = 4;

/// A performance gesture shared by the four-voice instruments.
/// Apply each gesture at its event frame, in sender order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyEvent {
    /// Strike a key. Velocity zero has the same effect as [`Self::Off`].
    On {
        /// MIDI key number.
        note: u8,
        /// Strike velocity, clamped to seven bits.
        velocity: u8,
    },
    /// Release a MIDI note number.
    Off(u8),
    /// Change how the held keys share the voices.
    Mode(VoiceMode),
}

/// Work for an instrument after [`Keyboard::apply`] updates key priority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum KeyAction {
    /// Leave the sounding voices alone.
    Ignore,
    /// Choose a polyphonic slot and start this note. The step is measured
    /// in units of `2^-32` turns per output frame.
    Assign(Note, u32),
    /// Release any polyphonic voices still playing this MIDI key.
    Release(u8),
    /// Resolve all slots with [`Keyboard::tuned_voice`]. Release empty
    /// slots. A spread edit preserves the attack of a still-gated voice,
    /// but a slot returning below Nyquist needs a new strike.
    Revoice {
        /// Retune gated voices in place instead of restarting them.
        retune: bool,
    },
}

/// Four most recently held roots, in priority order, with their strike velocities.
#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    /// Current voice allocation mode.
    pub mode: VoiceMode,
    held: [Option<Note>; POLYPHONY],
}

impl Keyboard {
    /// Silent polyphonic keyboard.
    pub const EMPTY: Self = Self {
        mode: VoiceMode::Poly,
        held: [None; POLYPHONY],
    };

    /// Decide which voices must change before rendering the next sample.
    ///
    /// The keyboard tracks held keys independently of voice stealing and
    /// release tails. Each instrument chooses a physical slot and knows how
    /// to retune its oscillators without disturbing a running envelope.
    pub fn apply(&mut self, event: KeyEvent, tuning: &Tuning) -> KeyAction {
        match event {
            KeyEvent::Mode(mode) => {
                // Only moving within unison leaves the same key on every
                // oscillator. A new chord or a return to Poly can change
                // both the pitch and the owner of each slot.
                let retune = self.mode.is_unison() && mode.is_unison();
                if self.set_mode(mode) {
                    KeyAction::Revoice { retune }
                } else {
                    KeyAction::Ignore
                }
            }
            KeyEvent::Off(note) | KeyEvent::On { note, velocity: 0 } => {
                // Poly can have a matching tail even after a key leaves
                // the priority list. In a stack only the newest key sounds.
                let newest = self.release(note);
                if self.mode == VoiceMode::Poly {
                    KeyAction::Release(note)
                } else if newest {
                    KeyAction::Revoice { retune: false }
                } else {
                    KeyAction::Ignore
                }
            }
            KeyEvent::On { note, velocity } => {
                // An unplayable key must never displace the current root.
                let Some((note, step)) = self.press_tuned(note, velocity, tuning) else {
                    return KeyAction::Ignore;
                };
                if self.mode == VoiceMode::Poly {
                    KeyAction::Assign(note, step)
                } else {
                    KeyAction::Revoice { retune: false }
                }
            }
        }
    }

    /// Select a voice mode. Returns true if the instrument needs to revoice.
    pub fn set_mode(&mut self, mode: VoiceMode) -> bool {
        core::mem::replace(&mut self.mode, mode) != mode
    }

    /// Remember a playable strike and return its note and base phase advance.
    /// Clamp velocity to seven bits. Unplayable pitches and zero velocity
    /// leave the held keys unchanged. Route MIDI note-offs to [`Self::release`].
    pub fn press_tuned(
        &mut self,
        number: u8,
        velocity: u8,
        tuning: &Tuning,
    ) -> Option<(Note, u32)> {
        let step = tuning.phase_step(number);
        if step == 0 || velocity == 0 {
            return None;
        }
        let note = Note {
            number,
            velocity: velocity.min(127),
        };
        self.press(note);
        Some((note, step))
    }

    /// Remember a playable nonzero-velocity strike, moving restrikes to the front.
    pub fn press(&mut self, note: Note) {
        let index = self
            .held
            .iter()
            .position(|n| n.is_some_and(|n| n.number == note.number))
            .unwrap_or(POLYPHONY - 1);
        self.held[..=index].rotate_right(1);
        self.held[0] = Some(note);
    }

    /// Forget a root. Returns true if it was the newest held key.
    /// In chord and unison modes this means the voices need to be rebuilt.
    pub fn release(&mut self, note: u8) -> bool {
        let Some(index) = self
            .held
            .iter()
            .position(|n| n.is_some_and(|n| n.number == note))
        else {
            return false;
        };
        self.held[index..].rotate_left(1);
        self.held[POLYPHONY - 1] = None;
        index == 0
    }

    /// Drop all key ownership while retaining the selected mode.
    pub fn clear(&mut self) {
        self.held.fill(None);
    }

    /// Sounding pitch and velocity in a slot when rebuilding the four voices.
    #[must_use]
    pub fn voice(&self, slot: usize) -> Option<Note> {
        let root = self.held[0]?;
        match self.mode {
            VoiceMode::Poly => self.held.get(slot).copied().flatten(),
            VoiceMode::Unison | VoiceMode::Spread(_) => (slot < POLYPHONY).then_some(root),
            VoiceMode::Chord(chord) => {
                // Drop just the out-of-range voice. Clamping would double
                // notes at the ends of the MIDI keyboard.
                let number = root.number.checked_add_signed(chord.interval(slot)?)?;
                (number < 128).then_some(Note { number, ..root })
            }
        }
    }

    /// Resolve a slot to its sounding note and phase advance in units of
    /// `2^-32` turns per output frame, including any unison detuning.
    /// Returns `None` for an empty slot, a pitch outside the MIDI range,
    /// or a base or detuned pitch at or above Nyquist.
    #[must_use]
    pub fn tuned_voice(&self, slot: usize, tuning: &Tuning) -> Option<(Note, u32)> {
        let note = self.voice(slot)?;
        let step = self.step(slot, tuning.phase_step(note.number));
        (step != 0).then_some((note, step))
    }

    /// Detune the four unison slots by the selected width. At the default
    /// width the offsets are approximately -7, -2, +2, and +7 cents.
    /// Return zero for increments reaching Nyquist.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The largest product is (u32::MAX >> 8) * 100, which fits in u32."
    )]
    pub fn step(&self, slot: usize, base: u32) -> u32 {
        let Some(spread) = self.mode.spread() else {
            return base;
        };

        // An oscillator's phase advance is proportional to frequency.
        // Offsetting it by 1/256 changes pitch by 1200 log2(1 + 1/256)
        // or about 6.75 cents. The inner pair moves a quarter as far.
        // Scale after the shift so 50 preserves the original rounding.
        let detune = if matches!(slot, 1 | 2) {
            base >> 10
        } else {
            base >> 8
        };
        let delta = detune * u32::from(spread) / 50;
        let step = if slot < 2 {
            base.saturating_sub(delta)
        } else {
            base.saturating_add(delta)
        };
        if step < (1 << 31) { step } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::{Chord, KeyAction, KeyEvent, Keyboard, Note, Tuning, VoiceMode};

    #[test]
    fn only_the_sounding_root_rebuilds_a_stack_on_release() {
        use KeyAction::{Assign, Ignore, Release, Revoice};
        use KeyEvent::{Mode, Off, On};

        let tuning = Tuning::new(8_000, 1).expect("valid clock");
        let mut keys = Keyboard::EMPTY;
        let quiet = Note {
            number: 48,
            velocity: 31,
        };
        let low = On {
            note: 48,
            velocity: 31,
        };
        let high = On {
            note: 67,
            velocity: 109,
        };
        let restart = Revoice { retune: false };

        // Each row follows the last, including controls at the same frame.
        for (event, expected) in [
            (low, Assign(quiet, tuning.phase_step(48))),
            (Mode(VoiceMode::Chord(Chord::MAJOR)), restart),
            (high, restart),
            (Off(48), Ignore),
            (low, restart),
            (high, restart),
            (Mode(VoiceMode::Unison), restart),
            (Mode(VoiceMode::Spread(12)), Revoice { retune: true }),
            (Mode(VoiceMode::Spread(12)), Ignore),
            (
                On {
                    note: 127,
                    velocity: 100,
                },
                Ignore,
            ),
            (
                On {
                    note: 67,
                    velocity: 0,
                },
                restart,
            ),
        ] {
            assert_eq!(keys.apply(event, &tuning), expected, "{event:?}");
        }
        assert_eq!(keys.voice(0), Some(quiet));
        assert_eq!(keys.apply(Off(67), &tuning), Ignore);
        assert_eq!(keys.apply(Mode(VoiceMode::Poly), &tuning), restart);
        assert_eq!(keys.apply(Off(48), &tuning), Release(48));
        assert_eq!(keys.voice(0), None);
    }

    #[test]
    fn ignored_strikes_preserve_priority_and_repeated_modes_do_not_retrigger() {
        let tuning = Tuning::new(8_000, 1).expect("valid clock");
        let mut keys = Keyboard::EMPTY;
        let root = Note {
            number: 60,
            velocity: 127,
        };
        assert_eq!(
            keys.press_tuned(60, 255, &tuning),
            Some((root, tuning.phase_step(60)))
        );
        assert_eq!(keys.press_tuned(62, 0, &tuning), None);
        assert_eq!(keys.press_tuned(127, 90, &tuning), None);
        assert_eq!(keys.press_tuned(128, 90, &tuning), None);
        assert_eq!(keys.voice(0), Some(root));
        assert_eq!(keys.voice(1), None);
        assert!(!keys.set_mode(VoiceMode::Poly));
        assert!(keys.set_mode(VoiceMode::Unison));
        assert!(!keys.set_mode(VoiceMode::Unison));
        assert_eq!(keys.voice(3), Some(root));
    }

    #[test]
    fn tuned_slots_follow_held_notes_and_chord_intervals() {
        let tuning = Tuning::new(44_100, 1).expect("valid clock");
        let mut keys = Keyboard::EMPTY;
        let root = Note {
            number: 60,
            velocity: 93,
        };
        keys.press(root);
        let latest = Note {
            number: 72,
            velocity: 54,
        };
        keys.press(latest);
        assert_eq!(
            keys.tuned_voice(1, &tuning),
            Some((root, tuning.phase_step(60)))
        );

        keys.mode = VoiceMode::Chord(Chord::MAJOR);
        let third = Note {
            number: 76,
            ..latest
        };
        assert_eq!(
            keys.tuned_voice(1, &tuning),
            Some((third, tuning.phase_step(76)))
        );
        assert_eq!(keys.tuned_voice(3, &tuning), None);
        keys.press(Note {
            number: 124,
            ..root
        });
        assert_eq!(keys.tuned_voice(1, &tuning), None);
    }

    #[test]
    fn a_clipped_interval_drops_only_its_voice_and_release_restores_the_earlier_root() {
        let mut keys = Keyboard::EMPTY;
        let octaves = Chord::from_intervals(&[-12, 0, 12]).expect("octaves");
        keys.set_mode(VoiceMode::Chord(octaves));
        let low = Note {
            number: 0,
            velocity: 45,
        };
        let high = Note {
            number: 127,
            velocity: 86,
        };
        keys.press(low);
        assert_eq!(keys.voice(0), None);
        assert_eq!(keys.voice(1), Some(low));
        assert_eq!(keys.voice(2), Some(Note { number: 12, ..low }));
        keys.press(high);
        assert_eq!(
            keys.voice(0),
            Some(Note {
                number: 115,
                ..high
            })
        );
        assert_eq!(keys.voice(1), Some(high));
        assert_eq!(keys.voice(2), None);
        assert_eq!(keys.voice(4), None);
        assert!(keys.release(127));
        assert_eq!(keys.voice(1), Some(low));
    }

    #[test]
    fn unison_width_is_symmetric_and_the_center_setting_matches_legacy_rounding() {
        let mut keys = Keyboard::EMPTY;
        let note = Note {
            number: 69,
            velocity: 100,
        };
        keys.press(note);
        let base = 1_024_123;
        for (mode, expected) in [
            (VoiceMode::Spread(0), [base; 4]),
            (
                VoiceMode::Spread(25),
                [1_022_123, 1_023_623, 1_024_623, 1_026_123],
            ),
            (
                VoiceMode::Spread(50),
                [1_020_123, 1_023_123, 1_025_123, 1_028_123],
            ),
            (
                VoiceMode::Unison,
                [1_020_123, 1_023_123, 1_025_123, 1_028_123],
            ),
            (
                VoiceMode::Spread(100),
                [1_016_123, 1_022_123, 1_026_123, 1_032_123],
            ),
            (
                VoiceMode::Spread(255),
                [1_016_123, 1_022_123, 1_026_123, 1_032_123],
            ),
        ] {
            assert!(mode.is_unison());
            keys.set_mode(mode);
            for (slot, step) in expected.into_iter().enumerate() {
                assert_eq!(keys.voice(slot), Some(note));
                assert_eq!(keys.step(slot, base), step);
            }
        }
        assert!(!VoiceMode::Chord(Chord::MAJOR).is_unison());
        assert!(!VoiceMode::Poly.is_unison());
    }

    #[test]
    fn tuning_checks_nyquist_before_and_after_unison_detuning() {
        let mut keys = Keyboard::EMPTY;
        let note = Note {
            number: 69,
            velocity: 100,
        };
        keys.press(note);
        keys.mode = VoiceMode::Unison;
        // At 879 Hz even the base pitch of A4 exceeds Nyquist.
        // At 882 Hz only the sharpest unison slot crosses it.
        let low = Tuning::new(879, 1).expect("valid clock");
        let high = Tuning::new(882, 1).expect("valid clock");
        assert_eq!(keys.tuned_voice(0, &low), None);
        for i in 0..3 {
            assert_eq!(
                keys.tuned_voice(i, &high),
                Some((note, keys.step(i, high.phase_step(note.number))))
            );
        }
        assert_eq!(keys.tuned_voice(3, &high), None);
        keys.set_mode(VoiceMode::Spread(100));
        assert_eq!(keys.tuned_voice(3, &high), None);
        keys.set_mode(VoiceMode::Spread(0));
        assert_eq!(
            keys.tuned_voice(3, &high),
            Some((note, high.phase_step(69)))
        );
    }
}
