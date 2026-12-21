//! Saved edits to factory patterns. Each packed or sparse record covers one
//! sixteen-step bar. A bank stores these records in ascending address order,
//! optionally preceded by a song with scene memories and a performance take.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The saved format bounds lanes, slots, bars, steps, and note payloads."
)]

#[cfg(feature = "song")]
mod song;
#[cfg(feature = "song")]
pub use song::{MAX_SONG_LEN, Scene, Song, read_song, write_song};

use wavegraph_core::midi::Note;
use wavegraph_sequencer::drum::DrumEdit;

/// Low byte of a saved bar identity. Slot and bar indices start at zero.
/// Slots 1–15 keep the original one-based nibble. Slot 16 uses the four
/// values immediately following slot 15 so IDs stay nonzero and sorted.
#[must_use]
pub const fn bar_key(slot: u8, bar: u8) -> Option<u8> {
    if slot >= 16 || bar >= 4 {
        return None;
    }
    Some(if slot == 15 { 0xf4 } else { (slot + 1) << 4 } | bar)
}

/// Recover the zero-based slot and bar from a saved identity's low byte.
#[must_use]
pub const fn slot_bar(key: u8) -> Option<(u8, u8)> {
    match key {
        0xf4..=0xf7 => Some((15, key & 3)),
        _ if key >= 0x10 && key & 15 < 4 => Some(((key >> 4) - 1, key & 3)),
        _ => None,
    }
}

/// Number of instrument bank IDs in the saved pattern format.
pub const EDIT_BANK_COUNT: usize = 13;
/// Largest sparse record, including its tag and sixteen six-voice steps.
pub const MAX_BAR_BYTES: usize = 4 + 16 * (2 + 6 * 2);
/// A stored step overrides some or all of the factory events.
pub const EDITED: u8 = 0x80;
/// A melodic step carries the generator's tie and incoming slide bits.
pub const GENERATED: u8 = 0x40;
const PACKED: u16 = 0x8000;
const VOICES: u8 = 0x3f;

/// The kits whose sparse steps carry a separate stored-note mask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kit {
    /// TR-808 with cowbell in the sixth saved lane.
    Tr808,
    /// TR-909 with ride in the sixth saved lane.
    Tr909,
}

impl Kit {
    /// Kit associated with the instrument nibble in a saved bar ID.
    #[must_use]
    pub const fn from_id(id: u16) -> Option<Self> {
        match (id >> 8) & 15 {
            3 => Some(Self::Tr909),
            4 => Some(Self::Tr808),
            _ => None,
        }
    }

    /// Place an instrument's six voices in the original on-disk lane order.
    #[must_use]
    pub const fn lanes<T: Copy>(self, voices: [T; 6]) -> [T; 6] {
        match self {
            Self::Tr909 => voices,
            Self::Tr808 => {
                let [kick, snare, closed, open, clap, cowbell] = voices;
                [kick, snare, clap, closed, open, cowbell]
            }
        }
    }
}

/// One saved override. A zero mask inherits the factory step.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Step {
    /// Edit and generator flags followed by the six replaced voice bits.
    pub mask: u8,
    /// Little-endian pitch/velocity words, including native articulation bits.
    pub notes: [u16; 6],
}

impl Step {
    /// An unedited step that inherits its factory events.
    pub const EMPTY: Self = Self {
        mask: 0,
        notes: [0; 6],
    };

    /// Read a drum override in saved lane order. A silent overridden voice
    /// is an explicit rest, including in older packed generator bars.
    ///
    /// # Panics
    /// Panics if `lane` is outside the six saved lanes.
    #[must_use]
    pub fn drum_edit(&self, lane: usize) -> DrumEdit {
        let note = Self::unpack_note(self.notes[lane]);
        if self.mask & (1 << lane) == 0 {
            DrumEdit::Inherit
        } else {
            note.map_or(DrumEdit::Erase, DrumEdit::Hit)
        }
    }

    /// Change only this voice, retaining all other saved words and flags.
    /// Restoring the last overridden voice removes the step from the bank.
    ///
    /// # Panics
    /// Panics if `lane` is outside the six saved lanes.
    pub fn set_drum_edit(&mut self, lane: usize, edit: DrumEdit) {
        if self.drum_edit(lane) == edit {
            return;
        }
        let bit = 1 << lane;
        self.notes[lane] = edit
            .hit()
            .map_or(0, |n| u16::from_le_bytes([n.number, n.velocity]));
        if edit.overrides_source() {
            self.mask |= EDITED | bit;
        } else {
            self.mask &= !bit;
            if self.mask & VOICES == 0 {
                *self = Self::EMPTY;
            }
        }
    }

    /// A two-tick factory strike keeps its gate when copied into a sparse
    /// drum override. Manual hits use six ticks. Bit 7 is outside the MIDI
    /// pitch and is only a tie in generated melodic words. The packed kit
    /// format requires an exact pitch match, so it never drops this flag.
    #[must_use]
    pub fn short_gate(&self, lane: usize) -> bool {
        self.mask & GENERATED == 0 && self.notes.get(lane).is_some_and(|word| word & 0x80 != 0)
    }

    /// Set a drum strike and its gate together, including a gate-only change.
    ///
    /// # Panics
    /// Panics if `lane` is outside the six saved lanes.
    pub fn set_drum_hit(&mut self, lane: usize, note: Note, short: bool) {
        self.set_drum_edit(lane, DrumEdit::Hit(note));
        self.notes[lane] =
            u16::from_le_bytes([note.number | (u8::from(short) << 7), note.velocity]);
    }

    /// Expand a generator word using the kit's preferred MIDI notes in saved lane order.
    #[must_use]
    pub fn from_packed(word: u16, pads: Option<[u8; 6]>) -> Self {
        let [hits, velocity] = word.to_le_bytes();
        let mut step = Self::EMPTY;
        if let Some(pads) = pads {
            step.mask = EDITED | VOICES;
            for (lane, pitch) in pads.into_iter().enumerate() {
                if hits & (1 << lane) != 0 {
                    step.notes[lane] = u16::from_le_bytes([pitch, velocity]);
                }
            }
        } else {
            step.mask = EDITED | GENERATED | u8::from(velocity != 0);
            step.notes[0] = word;
        }
        step
    }

    fn packed(self, pads: Option<[u8; 6]>) -> Option<u16> {
        let Some(pads) = pads else {
            let [_, velocity] = self.notes[0].to_le_bytes();
            let mask = EDITED | GENERATED | u8::from(velocity != 0);
            return (self.mask == mask).then_some(self.notes[0]);
        };
        if self.mask != EDITED | VOICES {
            return None;
        }
        let mut hits = 0;
        let mut velocity = 0;
        for (lane, (word, key)) in self.notes.into_iter().zip(pads).enumerate() {
            if word != 0 {
                let [pitch, strength] = word.to_le_bytes();
                if strength == 0 || pitch != key || (velocity != 0 && velocity != strength) {
                    return None;
                }
                hits |= 1 << lane;
                velocity = strength;
            }
        }
        Some(u16::from_le_bytes([hits, velocity]))
    }

    /// Incoming slide on a generated melodic step.
    #[must_use]
    pub fn slide(self) -> Option<bool> {
        (self.mask & GENERATED != 0).then_some(self.notes[0] & 0x8000 != 0)
    }

    /// Whether the generated note ties into the next step.
    #[must_use]
    pub fn tied(self) -> bool {
        self.mask & GENERATED != 0 && self.notes[0] & 0x80 != 0
    }

    /// Whether the step overrides any factory content, including an explicit rest.
    #[must_use]
    pub fn edited(self) -> bool {
        self.mask != 0
    }

    /// Sounding MIDI notes in saved lane order.
    pub fn notes(&self) -> impl Iterator<Item = Note> + '_ {
        self.lane_notes().map(|(_, note)| note)
    }

    /// Sounding MIDI notes with their original lane indices.
    pub fn lane_notes(&self) -> impl Iterator<Item = (usize, Note)> + '_ {
        self.notes
            .iter()
            .enumerate()
            .filter(|(lane, _)| self.mask & (1 << lane) != 0)
            .filter_map(|(lane, &word)| Self::unpack_note(word).map(|n| (lane, n)))
    }

    fn unpack_note(word: u16) -> Option<Note> {
        let [pitch, velocity] = word.to_le_bytes();
        let velocity = velocity & 127;
        (velocity != 0).then_some(Note {
            number: pitch & 127,
            velocity,
        })
    }
}

fn valid_id(id: u16) -> bool {
    id >> 12 < 4
        && usize::from((id >> 8) & 15) < EDIT_BANK_COUNT
        && slot_bar(id.to_le_bytes()[0]).is_some()
}

struct Input<F> {
    read: F,
    pos: usize,
}

impl<F: Fn(usize) -> Option<u8>> Input<F> {
    fn byte(&mut self) -> Option<u8> {
        let byte = (self.read)(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    fn word(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }

    fn sparse_masks(&mut self, drums: bool) -> Option<(u8, u8)> {
        let mask = self.byte()?;
        if mask & EDITED == 0 {
            return None;
        }
        let voices = mask & VOICES;
        let stored = if drums { self.byte()? } else { voices };
        (stored & !voices == 0).then_some((mask, stored))
    }

    fn skip_sparse(&mut self, drums: bool) -> Option<()> {
        let (_, stored) = self.sparse_masks(drums)?;
        self.pos += 2 * stored.count_ones() as usize;
        Some(())
    }

    fn sparse(&mut self, drums: bool) -> Option<Step> {
        let (mask, stored) = self.sparse_masks(drums)?;
        let mut step = Step {
            mask,
            ..Step::EMPTY
        };
        for (lane, note) in step.notes.iter_mut().enumerate() {
            if stored & (1 << lane) != 0 {
                *note = self.word()?;
            }
        }
        Some(step)
    }
}

/// Visit each complete record in ascending ID order, including its original bytes.
/// Returns `None` on the first malformed record. Earlier records have already been visited.
pub fn visit_bars(mut bytes: &[u8], mut bar: impl FnMut(u16, &[u8])) -> Option<()> {
    let mut previous = 0;
    while !bytes.is_empty() {
        let mut input = Input {
            read: |i: usize| bytes.get(i).copied(),
            pos: 0,
        };
        let tag = input.word()?;
        let id = tag & !PACKED;
        if id <= previous || !valid_id(id) {
            return None;
        }
        if tag & PACKED != 0 {
            input.pos += 32;
        } else {
            let mask = input.word()?;
            if mask == 0 {
                return None;
            }
            for _ in 0..mask.count_ones() {
                input.skip_sparse(Kit::from_id(id).is_some())?;
            }
        }
        let (record, rest) = bytes.split_at_checked(input.pos)?;
        bar(id, record);
        previous = id;
        bytes = rest;
    }
    Some(())
}

/// Read contiguous steps from an indexed record. Offset zero addresses its tag.
/// A caller can supply atomic byte loads and read just the current playback step.
/// Pass the kit's MIDI notes in saved lane order, or `None` for a melodic bank.
pub fn read_bar_steps(
    read: impl Fn(usize) -> Option<u8>,
    pads: Option<[u8; 6]>,
    first: u8,
    output: &mut [Step],
) -> Option<()> {
    if first >= 16 || output.len() > 16 - usize::from(first) {
        return None;
    }
    let mut input = Input { read, pos: 0 };
    let tag = input.word()?;
    if pads.is_some() != Kit::from_id(tag).is_some() {
        return None;
    }
    if tag & PACKED != 0 {
        input.pos += 2 * usize::from(first);
        for step in output {
            *step = Step::from_packed(input.word()?, pads);
        }
    } else {
        let mask = input.word()?;
        if mask == 0 {
            return None;
        }
        let mut remaining = mask >> first;
        if remaining.trailing_zeros() as usize >= output.len() {
            output.fill(Step::EMPTY);
            return Some(());
        }
        for _ in 0..(mask & ((1_u16 << first) - 1)).count_ones() {
            input.skip_sparse(pads.is_some())?;
        }
        for step in output {
            *step = if remaining & 1 == 0 {
                Step::EMPTY
            } else {
                input.sparse(pads.is_some())?
            };
            remaining >>= 1;
        }
    }
    Some(())
}

struct Output<'a> {
    bytes: &'a mut [u8],
    pos: usize,
}

impl Output<'_> {
    fn push(&mut self, bytes: &[u8]) -> Option<()> {
        let end = self.pos.checked_add(bytes.len())?;
        self.bytes.get_mut(self.pos..end)?.copy_from_slice(bytes);
        self.pos = end;
        Some(())
    }

    fn sparse(&mut self, step: Step, drums: bool) -> Option<()> {
        if step.mask & EDITED == 0 {
            return None;
        }
        self.push(&[step.mask])?;
        let mut stored = step.mask & VOICES;
        if drums {
            for (lane, note) in step.notes.iter().enumerate() {
                if *note == 0 {
                    stored &= !(1 << lane);
                }
            }
            self.push(&[stored])?;
        }
        for (lane, note) in step.notes.iter().enumerate() {
            if stored & (1 << lane) != 0 {
                self.push(&note.to_le_bytes())?;
            }
        }
        Some(())
    }
}

/// Write a bar from a stable view of its sixteen steps into caller-owned storage.
/// Returns zero for an inherited bar, or `None` for an invalid edit or insufficient space.
/// A failed write may have modified the scratch buffer.
pub fn write_bar(
    id: u16,
    pads: Option<[u8; 6]>,
    step_at: impl Fn(u8) -> Step,
    bytes: &mut [u8],
) -> Option<usize> {
    if !valid_id(id) || pads.is_some() != Kit::from_id(id).is_some() {
        return None;
    }
    let mut output = Output { bytes, pos: 0 };
    let mut packed = [0; 16];
    if (0..16).zip(&mut packed).all(|(i, word)| {
        let Some(value) = step_at(i).packed(pads) else {
            return false;
        };
        *word = value;
        true
    }) {
        output.push(&(id | PACKED).to_le_bytes())?;
        for word in packed {
            output.push(&word.to_le_bytes())?;
        }
    } else {
        output.pos = 4;
        let mut mask = 0u16;
        for i in 0..16 {
            let step = step_at(i);
            if step.edited() {
                mask |= 1 << i;
                output.sparse(step, pads.is_some())?;
            }
        }
        if mask == 0 {
            return Some(0);
        }
        output.bytes[..2].copy_from_slice(&id.to_le_bytes());
        output.bytes[2..4].copy_from_slice(&mask.to_le_bytes());
    }
    Some(output.pos)
}

#[cfg(test)]
mod tests;
