//! One key transposes a voicing of two to four notes. Store signed offsets
//! from that key so a bass note can sit below it and an inversion can move
//! the key's own pitch to a different octave.

// Keep the original sixteen positions stable for callers using turn().
const FACTORY: [(&str, &[i8]); Chord::COUNT as usize] = [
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
    ("Oct", &[-12, 0, 12]),
    ("Power", &[0, 7, 12]),
    ("MinLo", &[-12, 0, 3, 7]),
    ("OpenM", &[0, 7, 16]),
    ("Openm", &[0, 7, 15]),
    ("m9", &[0, 3, 10, 14]),
    ("Rave", &[-12, 0, 7, 15]),
    ("5ths", &[0, 7, 14, 21]),
];

/// A transposable four-voice shape, in semitones relative to the played key.
///
/// Copy this value to remember a chord. It holds enough information to play
/// the shape, show its original name, and undo an inversion after recall.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chord {
    // Four six-bit slots occupy three bytes. Keeping alignment at one byte
    // limits the cost of carrying a chord in every voice mode message.
    slots: [u8; 3],
    // The low five bits name the factory entry or USER. The high three
    // hold the number of whole octaves in the original span (0..=4).
    tag: u8,
}

impl Default for Chord {
    fn default() -> Self {
        Self::MAJOR
    }
}

const USER: u8 = 31;
const _: () = assert!(Chord::COUNT <= USER);

impl Chord {
    /// Number of factory voicings.
    pub const COUNT: u8 = 24;

    /// Major triad.
    pub const MAJOR: Self = Self::factory(0);

    /// Minor seventh (root, minor third, perfect fifth, and minor seventh).
    pub const MINOR_SEVENTH: Self = Self::factory(3);

    const fn factory(index: u8) -> Self {
        Self::new(FACTORY[index as usize].1, index)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_sign_loss,
        reason = "Two to four sorted offsets in -24..=24 span at most 48 semitones."
    )]
    const fn new(intervals: &[i8], source: u8) -> Self {
        let span = intervals[intervals.len() - 1] - intervals[0];
        let octaves = span as u8 / 12;
        Self {
            slots: Self::pack(intervals),
            tag: (octaves << 5) | source,
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_sign_loss,
        reason = "Four intervals in -24..=24 fit in 24 bits after adding 25."
    )]
    const fn pack(intervals: &[i8]) -> [u8; 3] {
        // Reserve zero for unused slots. Adding 25 maps -24..=24 onto
        // 1..=49, so the slot for a played unison (25) stays audible.
        let mut bits = 0_u32;
        let mut i = intervals.len();
        while i != 0 {
            i -= 1;
            bits = (bits << 6) | (intervals[i] + 25) as u32;
        }
        let [a, b, c, _] = bits.to_le_bytes();
        [a, b, c]
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "The shift is at most 18 bits and the decoded value is in 0..=49."
    )]
    pub(super) fn interval(self, slot: usize) -> Option<i8> {
        if slot >= 4 {
            return None;
        }
        let [a, b, c] = self.slots;
        let bits = u32::from_le_bytes([a, b, c, 0]);
        let stored = (bits >> (6 * slot)) & 63;
        (stored != 0).then_some(stored as i8 - 25)
    }

    /// Sounding offsets in ascending order, followed by any unused slots.
    #[must_use]
    pub fn intervals(self) -> [Option<i8>; 4] {
        core::array::from_fn(|i| self.interval(i))
    }

    /// Build a user voicing from two to four distinct semitone offsets
    /// in -24..=24. The played key (offset zero) may be omitted.
    #[must_use]
    pub fn from_intervals(intervals: &[i8]) -> Option<Self> {
        if !(2..=4).contains(&intervals.len()) || intervals.iter().any(|i| !(-24..=24).contains(i))
        {
            return None;
        }
        let mut buffer = [0; 4];
        let sorted = &mut buffer[..intervals.len()];
        sorted.copy_from_slice(intervals);
        sorted.sort_unstable();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }
        Some(Self::new(sorted, USER))
    }

    /// Learn two to four distinct MIDI pitches spanning at most two octaves.
    /// Playing the lowest captured key reproduces the original pitches.
    /// Simultaneous presses of the same key on different ports count once.
    /// Invalid MIDI keys or too many distinct pitches reject the whole take.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "At most four slots are used. Every pitch is in 0..=127 and at least the bass."
    )]
    pub fn learn(notes: impl IntoIterator<Item = u8>) -> Option<Self> {
        let mut pitches = [0; 4];
        let mut count = 0;
        for note in notes {
            let pitch = i8::try_from(note).ok()?;
            if !pitches[..count].contains(&pitch) {
                *pitches.get_mut(count)? = pitch;
                count += 1;
            }
        }

        // The first key struck might be an inner voice. Measure from
        // the bass to preserve the played inversion in any strike order.
        let held = &mut pitches[..count];
        let bass = *held.iter().min()?;
        for pitch in held.iter_mut() {
            *pitch -= bass;
        }
        Self::from_intervals(held)
    }

    /// Whether this shape was learned or built from custom intervals.
    #[must_use]
    pub const fn is_user(self) -> bool {
        self.tag & USER == USER
    }

    /// Short chord symbol for panel displays. Inverting preserves the name.
    #[must_use]
    pub fn name(self) -> &'static str {
        if self.is_user() {
            "USER"
        } else {
            FACTORY[usize::from(self.tag & USER)].0
        }
    }

    /// Browse factory voicings, starting each in its original position.
    /// From a user voicing, +1 selects the first and -1 selects the last.
    /// A stationary encoder keeps the exact current voicing.
    #[must_use]
    pub fn turn(self, delta: i8) -> Self {
        if delta == 0 {
            return self;
        }
        let start = if self.is_user() {
            if delta > 0 { -1 } else { 0 }
        } else {
            i16::from(self.tag & USER)
        };
        let index = start
            .saturating_add(i16::from(delta))
            .rem_euclid(i16::from(Self::COUNT));
        Self::factory(index.to_le_bytes()[0])
    }

    /// Move the bass above the top note for each positive step, or the
    /// top note below the bass for each negative step. Stop before a
    /// voice would pass two octaves above or below the played key.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_wrap,
        reason = "Two to four offsets, each within 24 semitones, shift by at most 60."
    )]
    pub fn invert(mut self, delta: i8) -> Self {
        if delta == 0 {
            return self;
        }
        let mut buffer = [0; 4];
        let mut count = 0;
        for offset in self.intervals().into_iter().flatten() {
            buffer[count] = offset;
            count += 1;
        }

        // A closed triad needs a 12-semitone shift. To pass a doubled
        // octave or an open voicing, use the smallest multiple of 12
        // strictly greater than the original span. The new span remains
        // smaller than this period, so each turn moves just one voice,
        // and turning back restores it exactly.
        let period = 12 * ((self.tag >> 5) as i8 + 1);
        let last = count - 1;
        let notes = &mut buffer[..count];
        for _ in 0..delta.unsigned_abs() {
            if delta > 0 {
                let next = notes[0] + period;
                if next > 24 {
                    break;
                }
                notes.rotate_left(1);
                notes[last] = next;
            } else {
                let next = notes[last] - period;
                if next < -24 {
                    break;
                }
                notes.rotate_right(1);
                notes[0] = next;
            }
        }
        self.slots = Self::pack(notes);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{Chord, FACTORY};

    #[test]
    fn catalog_round_trips_each_unique_voicing_and_keeps_the_original_order() {
        assert_eq!(size_of::<Chord>(), 4);
        let mut chord = Chord::default();
        for (i, &(name, offsets)) in FACTORY.iter().enumerate() {
            assert!(!chord.is_user());
            assert_eq!(chord.name(), name);
            assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(!FACTORY[..i].iter().any(|entry| entry.1 == offsets));
            let custom = Chord::from_intervals(offsets).expect("valid factory shape");
            assert_eq!(chord.intervals(), custom.intervals());
            assert_eq!(
                chord.intervals(),
                core::array::from_fn(|i| offsets.get(i).copied())
            );
            assert_eq!(chord.turn(1).turn(-1), chord);
            chord = chord.turn(1);
        }
        assert_eq!(chord, Chord::MAJOR);
        assert_eq!(chord.turn(3), Chord::MINOR_SEVENTH);
        assert_eq!(chord.turn(15).name(), "mAdd9");
    }

    #[test]
    fn learning_measures_from_the_bass_and_rejects_partial_takes() {
        let learned = Chord::learn([67, 60, 64, 67, 84]).expect("four distinct pitches");
        assert_eq!(learned.intervals(), [Some(0), Some(4), Some(7), Some(24)]);
        assert_eq!(Chord::learn([103, 107, 110, 127]), Some(learned));
        assert!(learned.is_user());
        assert_eq!(learned.name(), "USER");
        assert_eq!(learned.turn(0), learned);
        assert_eq!(learned.turn(1), Chord::MAJOR);
        assert_eq!(learned.turn(-1), Chord::MAJOR.turn(-1));
        assert_eq!(Chord::learn([]), None);
        assert_eq!(Chord::learn([60, 60]), None);
        assert_eq!(Chord::learn([60, 64, 67, 71, 74]), None);
        assert_eq!(Chord::learn([0, 25]), None);
        assert_eq!(Chord::learn([126, 128]), None);
    }

    #[test]
    fn signed_custom_offsets_do_not_require_the_root() {
        let custom = Chord::from_intervals(&[24, -24, -1]).expect("within two octaves");
        assert_eq!(custom.intervals(), [Some(-24), Some(-1), Some(24), None]);
        assert_eq!(custom.invert(1), custom);
        assert_eq!(custom.invert(-1), custom);
        assert_eq!(Chord::from_intervals(&[0]), None);
        assert_eq!(Chord::from_intervals(&[0, 4, 7, 11, 14]), None);
        assert_eq!(Chord::from_intervals(&[0, 7, 0]), None);
        assert_eq!(Chord::from_intervals(&[-25, 0]), None);
        assert_eq!(Chord::from_intervals(&[0, 25]), None);
    }

    #[test]
    fn inversion_moves_one_voice_and_reverses_even_on_wide_voicings() {
        let first = Chord::MAJOR.invert(1);
        assert_eq!(first.name(), "Maj");
        assert_eq!(first.intervals(), [Some(4), Some(7), Some(12), None]);
        assert_eq!(first.turn(0), first);
        assert_eq!(first.invert(-1), Chord::MAJOR);
        assert_eq!(
            first.invert(-2).intervals(),
            [Some(-5), Some(0), Some(4), None]
        );

        let spread = Chord::learn([48, 63, 67]).expect("open minor");
        assert_eq!(
            spread.invert(1).intervals(),
            [Some(15), Some(19), Some(24), None]
        );
        assert_eq!(spread.invert(1).invert(-1), spread);
        let power = Chord::from_intervals(&[0, 7, 12]).expect("doubled root");
        assert_eq!(
            power.invert(1).intervals(),
            [Some(7), Some(12), Some(24), None]
        );
        assert_eq!(power.invert(1).invert(-1), power);
    }

    #[test]
    fn large_encoder_deltas_stop_at_the_last_complete_inversion() {
        for i in 0..Chord::COUNT {
            let chord = Chord::factory(i);
            for (delta, unit) in [(i8::MIN, -1), (i8::MAX, 1)] {
                let limit = chord.invert(delta);
                assert_eq!(limit.invert(unit), limit);
                let mut step = chord;
                for _ in 0..delta.unsigned_abs() {
                    let next = step.invert(unit);
                    if next == step {
                        break;
                    }
                    assert_eq!(next.invert(-unit), step);
                    step = next;
                }
                assert_eq!(limit, step);
            }
        }
    }
}
