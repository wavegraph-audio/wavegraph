//! Held-key priority and voicing for four-voice instruments.

use wavegraph_core::{Tuning, midi::Note};

const CHORD_COUNT: u8 = 16;
const CHORDS: [(&str, &[u8]); CHORD_COUNT as usize] = [
    ("Maj", &[0, 4, 7]),
    ("Min", &[0, 3, 7]),
    ("Maj7", &[0, 4, 7, 11]),
    ("m7", &[0, 3, 7, 10]),
    ("7", &[0, 4, 7, 10]),
    ("Sus2", &[0, 2, 7]),
    ("Sus4", &[0, 5, 7]),
    ("Dim", &[0, 3, 6]),
    ("Aug", &[0, 4, 8]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
    ("Dim7", &[0, 3, 6, 9]),
    ("m7b5", &[0, 3, 6, 10]),
    ("mMaj7", &[0, 3, 7, 11]),
    ("Add9", &[0, 4, 7, 14]),
    ("mAdd9", &[0, 3, 7, 14]),
];

/// A root-position chord of up to four notes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Chord(u8);

impl Chord {
    /// Major triad.
    pub const MAJOR: Self = Self(0);

    /// Minor seventh (root, minor third, perfect fifth, and minor seventh).
    pub const MINOR_SEVENTH: Self = Self(3);

    /// Short chord symbol for panel displays.
    #[must_use]
    pub fn name(self) -> &'static str {
        CHORDS[usize::from(self.0)].0
    }

    /// Move through the chord catalog, wrapping at either end.
    #[must_use]
    pub fn turn(self, delta: i8) -> Self {
        let i = i16::from(self.0).saturating_add(i16::from(delta));
        Self(i.rem_euclid(i16::from(CHORD_COUNT)).to_le_bytes()[0])
    }
}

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
}

/// Four most recently held roots, in priority order, with their strike velocities.
#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    /// Current voice allocation mode.
    pub mode: VoiceMode,
    held: [Option<Note>; 4],
}

impl Keyboard {
    /// Silent polyphonic keyboard.
    pub const EMPTY: Self = Self {
        mode: VoiceMode::Poly,
        held: [None; 4],
    };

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
            .unwrap_or(3);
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
        self.held[3] = None;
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
            VoiceMode::Unison => (slot < 4).then_some(root),
            VoiceMode::Chord(chord) => {
                let offset = *CHORDS[usize::from(chord.0)].1.get(slot)?;
                let number = root.number.checked_add(offset)?;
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

    /// Detune the four unison slots approximately −7, −2, +2 and +7 cents.
    /// Return zero for increments reaching Nyquist.
    #[must_use]
    pub fn step(&self, slot: usize, base: u32) -> u32 {
        if self.mode != VoiceMode::Unison {
            return base;
        }
        let step = match slot {
            0 => base.saturating_sub(base >> 8),
            1 => base.saturating_sub(base >> 10),
            2 => base.saturating_add(base >> 10),
            _ => base.saturating_add(base >> 8),
        };
        if step < (1 << 31) { step } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::{Chord, Keyboard, Note, Tuning, VoiceMode};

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
    }
}
