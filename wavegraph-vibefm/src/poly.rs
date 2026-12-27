//! Six independent keys, or one root transposing a chord. The three- and
//! four-note shapes come from the same catalog as the FM-1 keyboard.
use wavegraph_core::midi::Note;
use wavegraph_polysynth::Chord as Shape;

pub(crate) const VOICES: usize = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Key {
    pub(crate) note: Note,
    pub(crate) attack: u16,
}

/// Newest distinct pitch first, then empty positions.
pub(crate) type Keys = [Option<Key>; VOICES];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Chord {
    #[default]
    Off,
    Major,
    Minor,
    Major7,
    Minor7,
    Dominant7,
    Minor11,
}

impl Chord {
    const ALL: [Self; 7] = [
        Self::Off,
        Self::Major,
        Self::Minor,
        Self::Major7,
        Self::Minor7,
        Self::Dominant7,
        Self::Minor11,
    ];

    pub(crate) fn turn(self, delta: i8) -> Self {
        let index = Self::ALL
            .iter()
            .position(|&c| c == self)
            .expect("chord mode");
        let count = isize::try_from(Self::ALL.len()).expect("small set of chords");
        let next = isize::try_from(index)
            .expect("mode")
            .saturating_add(isize::from(delta))
            .rem_euclid(count);
        Self::ALL[usize::try_from(next).expect("nonnegative index")]
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Off => "POLY",
            Self::Major => "MAJ",
            Self::Minor => "MIN",
            Self::Major7 => "MAJ7",
            Self::Minor7 => "MIN7",
            Self::Dominant7 => "7",
            Self::Minor11 => "MIN11",
        }
    }

    pub(crate) fn notes(self, root: Note) -> [Option<Note>; VOICES] {
        let mut notes = [None; VOICES];
        notes[0] = Some(root);
        // The factory triads and sevenths are the first five catalog entries.
        // Extend m7 with a major ninth and perfect eleventh to fill six gates.
        let shape = match self {
            Self::Off => return notes,
            Self::Major => Shape::MAJOR,
            Self::Minor => Shape::MAJOR.turn(1),
            Self::Major7 => Shape::MAJOR.turn(2),
            Self::Minor7 | Self::Minor11 => Shape::MINOR_SEVENTH,
            Self::Dominant7 => Shape::MAJOR.turn(4),
        };
        // Drop pitches past the keyboard edge. Clamping them would put
        // several keys on the same note and give them conflicting releases.
        let transpose = |offset| {
            let number = root.number.checked_add_signed(offset)?;
            (number <= 127).then_some(Note { number, ..root })
        };
        for (i, offset) in shape.intervals().into_iter().enumerate() {
            notes[i] = offset.and_then(transpose);
        }
        if self == Self::Minor11 {
            notes[4] = transpose(14);
            notes[5] = transpose(17);
        }
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voicings_wrap_and_drop_out_of_range_pitches() {
        let key = Note {
            number: 60,
            velocity: 105,
        };
        let pitches = |chord: Chord, root| chord.notes(root).map(|n| n.map(|n| n.number));
        assert_eq!(Chord::Off.turn(-1), Chord::Minor11);
        assert_eq!(Chord::Minor11.turn(1), Chord::Off);
        assert_eq!(
            pitches(Chord::Minor11, key),
            [60, 63, 67, 70, 74, 77].map(Some)
        );
        assert_eq!(
            pitches(Chord::Minor11, Note { number: 124, ..key }),
            [Some(124), Some(127), None, None, None, None]
        );
        assert_eq!(
            pitches(Chord::Major, key),
            [Some(60), Some(64), Some(67), None, None, None]
        );
    }
}
