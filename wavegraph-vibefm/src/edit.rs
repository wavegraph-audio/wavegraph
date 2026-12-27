//! A VIBE pattern stores only deviations from a timed factory performance.
//! The first six bytes describe six drum lanes or an articulated root.
//! Polyphonic steps can add five pitch/velocity pairs to the root. The
//! cursor latches the entire chord so edits cannot change an open gate.
use crate::poly::VOICES;
use wavegraph_core::midi::Note;
use wavegraph_patterns::SLOTS;

pub(crate) type Pattern = [Edit; 64];
pub(crate) type Voicing = [Option<Note>; VOICES];
pub(crate) const EMPTY: Voicing = [None; VOICES];
pub(crate) type Versions = [[u32; SLOTS]; 4];
pub(crate) const INITIAL: Versions = [[0; SLOTS]; 4];

/// Resolve aliases with the same voice definitions as the sounding kits.
pub(crate) fn drum_lane(model: usize, pitch: u8) -> Option<usize> {
    match model {
        2 => wavegraph_808::Voice::from_midi_note(pitch).map(|v| v as usize),
        3 => wavegraph_909::Voice::from_midi_note(pitch).map(|v| v as usize),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BassEdit {
    Inherit,
    Rest,
    /// Gate is in 32-PPQN ticks. A slide holds until the next step.
    Play {
        note: Note,
        gate: u8,
        slide: bool,
    },
}

// A zero velocity erases a strike. Values above MIDI's maximum are
// available for markers without taking a velocity away from the player.
const ORIGINAL: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Edit([u8; 6], [[u8; 2]; VOICES - 1]);

const NO_EXTRA: [[u8; 2]; VOICES - 1] = [[0; 2]; VOICES - 1];
// A pitch outside MIDI with zero velocity distinguishes a literal single
// key from an old root that still follows the one-finger chord setting.
const SINGLE: [u8; 2] = [ORIGINAL, 0];

impl Edit {
    pub(crate) const INHERIT: Self = Self([ORIGINAL; 6], NO_EXTRA);
    pub(crate) const SILENT_KIT: Self = Self([0; 6], NO_EXTRA);
    pub(crate) const SILENT_BASS: Self = Self([0, 0, 0, 0, 1, ORIGINAL], NO_EXTRA);

    pub(crate) fn drum(self, voice: usize) -> Option<u8> {
        let v = self.0[voice];
        (v != ORIGINAL).then_some(v)
    }

    pub(crate) fn with_drum(mut self, voice: usize, velocity: Option<u8>) -> Self {
        self.0[voice] = velocity.unwrap_or(ORIGINAL);
        self
    }

    // New patterns also silence the base clip's knob automation. Retain this
    // flag through note edits until the player restores the factory cell.
    pub(crate) fn blank(self) -> bool {
        self.0[4] == 1
    }

    pub(crate) fn bass(self) -> BassEdit {
        let [velocity, number, gate, slide, ..] = self.0;
        match velocity {
            ORIGINAL => BassEdit::Inherit,
            0 => BassEdit::Rest,
            _ => BassEdit::Play {
                note: Note { number, velocity },
                gate,
                slide: slide != 0,
            },
        }
    }

    pub(crate) fn with_bass(self, edit: BassEdit) -> Self {
        let blank = u8::from(self.blank());
        match edit {
            BassEdit::Inherit => Self::INHERIT,
            BassEdit::Rest => Self([0, 0, 0, 0, blank, ORIGINAL], NO_EXTRA),
            BassEdit::Play { note, gate, slide } => Self(
                [
                    note.velocity,
                    note.number,
                    gate,
                    u8::from(slide),
                    blank,
                    ORIGINAL,
                ],
                NO_EXTRA,
            ),
        }
    }

    /// An empty voicing keeps one-key harmonization available on old
    /// patterns. Explicit chords always include the lowest pitch as root.
    pub(crate) fn voicing(self) -> Voicing {
        if !self.has_chord() {
            return EMPTY;
        }
        let mut notes = EMPTY;
        if let BassEdit::Play { note, .. } = self.bass() {
            notes[0] = Some(note);
            for (i, [number, velocity]) in self.1.into_iter().enumerate() {
                if velocity == 0 {
                    break;
                }
                notes[i.saturating_add(1)] = Some(Note { number, velocity });
            }
        }
        notes
    }

    pub(crate) fn has_chord(self) -> bool {
        self.1[0] != [0, 0]
    }

    /// The editor supplies a packed set in ascending pitch order.
    /// Keep the gate and tie when an edit changes the lowest note.
    pub(crate) fn with_voicing(self, notes: Voicing) -> Self {
        let Some(root) = notes[0] else {
            return self.with_bass(BassEdit::Rest);
        };
        let BassEdit::Play { gate, slide, .. } = self.bass() else {
            return self;
        };
        let mut edit = self.with_bass(BassEdit::Play {
            note: root,
            gate,
            slide,
        });
        edit.1[0] = SINGLE;
        let mut previous = root.number;
        for (i, note) in notes.into_iter().skip(1).flatten().enumerate() {
            debug_assert!(
                note.number > previous && note.number <= 127 && (1..=127).contains(&note.velocity)
            );
            edit.1[i] = [note.number, note.velocity];
            previous = note.number;
        }
        edit
    }

    pub(crate) fn bytes(self) -> [u8; 6] {
        self.0
    }

    /// Accept only canonical saved cells. In particular, an erased note
    /// cannot hide a pitch or gate that could reappear after an edit.
    pub(crate) fn decode(model: usize, bytes: [u8; 6]) -> Option<Self> {
        let valid = match model {
            0 | 1 => matches!(
                bytes,
                [ORIGINAL, ORIGINAL, ORIGINAL, ORIGINAL, ORIGINAL, ORIGINAL]
                    | [0, 0, 0, 0, 0..=1, ORIGINAL]
                    | [1..=127, 0..=127, 1..=8, 0..=1, 0..=1, ORIGINAL]
            ),
            2 | 3 => bytes.into_iter().all(|v| v <= 127 || v == ORIGINAL),
            _ => false,
        };
        valid.then_some(Self(bytes, NO_EXTRA))
    }
}

/// A zero length uses the factory loop. Shortening a phrase never discards
/// the steps beyond its end, so extending it can bring back a variation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Phrase {
    pub(crate) cells: Pattern,
    pub(crate) steps: u8,
}

impl Phrase {
    pub(crate) const FACTORY: Self = Self {
        cells: [Edit::INHERIT; 64],
        steps: 0,
    };
}

/// The control flow and each exchange slot remember their last complete
/// version of every pattern. A newer snapshot subsumes any skipped edits,
/// including edits to a slot that is no longer selected.
pub(crate) struct Score {
    patterns: [[Phrase; SLOTS]; 4],
    versions: Versions,
}

impl Score {
    pub(crate) const EMPTY: Self = Self {
        patterns: [[Phrase::FACTORY; SLOTS]; 4],
        versions: INITIAL,
    };

    pub(crate) fn get(&self, ch: usize, slot: u8) -> &Phrase {
        &self.patterns[ch][usize::from(slot)]
    }

    #[cfg(test)]
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Phrase> {
        self.patterns.iter().flatten()
    }

    /// A newly assigned engine starts with an empty audio lane. Publish
    /// every slot, even when its edit bytes match those of the old engine.
    pub(crate) fn exchange(&mut self, ch: usize, other: &mut [Phrase; SLOTS]) {
        core::mem::swap(&mut self.patterns[ch], other);
        for version in &mut self.versions[ch] {
            *version = version.wrapping_add(1);
        }
    }

    pub(crate) fn replace(&mut self, ch: usize, slot: u8, pattern: Phrase) {
        let i = usize::from(slot);
        if self.patterns[ch][i] != pattern {
            self.patterns[ch][i] = pattern;
            self.versions[ch][i] = self.versions[ch][i].wrapping_add(1);
        }
    }

    pub(crate) fn sync_from(&mut self, source: &Self) {
        source.changed(&mut self.versions, |ch, slot, pattern| {
            self.patterns[ch][usize::from(slot)] = *pattern;
        });
    }

    pub(crate) fn changed(
        &self,
        applied: &mut Versions,
        mut update: impl FnMut(usize, u8, &Phrase),
    ) {
        for (ch, slots) in applied.iter_mut().enumerate() {
            if *slots == self.versions[ch] {
                continue;
            }
            for (slot, version) in slots.iter_mut().enumerate() {
                let latest = self.versions[ch][slot];
                if *version != latest {
                    update(
                        ch,
                        u8::try_from(slot).expect("16 slots"),
                        &self.patterns[ch][slot],
                    );
                    *version = latest;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_core::midi::MidiMessage;
    use wavegraph_patterns::Bank;
    use wavegraph_sequencer::TICKS_PER_STEP;

    #[test]
    fn factory_kits_have_at_most_one_two_tick_hit_per_cell_and_lane() {
        // This is why an editable kit cell can store just the velocity.
        // If the catalog grows flams, preserve their offsets before projecting.
        for ch in [2, 3] {
            for slot in 0..SLOTS {
                let clip = Bank::ACID_RACK[ch].clip(slot).expect("factory slot");
                let mut hits = [[None; 6]; 64];
                for event in clip.events {
                    let i = usize::from(event.tick() / TICKS_PER_STEP);
                    let phase = event.tick() % TICKS_PER_STEP;
                    match event.message() {
                        MidiMessage::On(n) => {
                            let lane = drum_lane(ch, n.number).expect("known kit pitch");
                            assert_eq!(phase, 0);
                            assert!(hits[i][lane].replace(n.number).is_none());
                        }
                        MidiMessage::Off(pitch) => {
                            let lane = drum_lane(ch, pitch).expect("known kit pitch");
                            assert_eq!(phase, 2);
                            assert_eq!(hits[i][lane].take(), Some(pitch));
                        }
                        MidiMessage::Control(..) => {}
                    }
                }
                assert_eq!(hits, [[None; 6]; 64]);
            }
        }
    }

    #[test]
    fn reject_ambiguous_cells_and_out_of_range_midi() {
        for bytes in [
            [1, 0, 0, 0, 0, 255],
            [10, 128, 4, 0, 0, 255],
            [0, 0, 0, 1, 0, 255],
            [1, 2, 9, 1, 0, 255],
            [0, 0, 0, 0, 2, 255],
            [255, 0, 0, 0, 0, 0],
        ] {
            assert_eq!(Edit::decode(0, bytes), None);
        }
        assert_eq!(Edit::decode(3, [0, 255, 0, 128, 0, 0]), None);
        assert_eq!(Edit::decode(4, [0; 6]), None);
    }
}
