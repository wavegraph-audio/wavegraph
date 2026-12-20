//! Step entry and playable 303 phrases. The panel captures up to a bar
//! once. Each key writes ordinary independent steps so playback, MIDI,
//! saving, and subsequent edits use the existing note path.

use super::{Address, AtomicU16, Bar, Edits, Ordering, Part, Step};
use crate::{
    panel::turn_index,
    sequencer::{SeqPage, Sequencer, save::SaveStatus, song::Song},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Step,
    Armed,
    Writing,
    StepWithUndo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Notice {
    Empty,
    TooLong,
    Range,
    Unsupported,
    Restored,
}

/// Only the controls travel with panel and display snapshots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    pub(crate) stride: u8,
    pub(crate) width: u8,
    pub(crate) rotation: u8,
    mode: Mode,
    notice: Option<Notice>,
}

impl Entry {
    pub(crate) const INITIAL: Self = Self {
        stride: 0,
        width: 4,
        rotation: 0,
        mode: Mode::Step,
        notice: None,
    };

    pub(crate) fn active(self) -> bool {
        matches!(self.mode, Mode::Armed | Mode::Writing)
    }

    pub(crate) fn can_undo(self) -> bool {
        matches!(self.mode, Mode::Writing | Mode::StepWithUndo)
    }

    pub(crate) fn message(self) -> Option<&'static str> {
        Some(match self.notice? {
            Notice::Empty => "NO NOTES TO COPY    ",
            Notice::TooLong => "PAST END OF BAR     ",
            Notice::Range => "PITCH OUT OF RANGE  ",
            Notice::Unsupported => "CANNOT COPY PHRASE  ",
            Notice::Restored => "BAR RESTORED        ",
        })
    }

    pub(crate) fn clear_message(&mut self) {
        self.notice = None;
    }

    pub(crate) fn leave_bar(&mut self) {
        self.mode = Mode::Step;
        self.rotation = 0;
        self.clear_message();
    }
}

/// Only the panel accesses the clipboard. Keep it in the edit pool's
/// plugin RAM, outside both the sixteen live bars and the audio path.
pub(super) struct Phrase {
    words: [AtomicU16; 16],
    before: Bar,
}

impl Phrase {
    pub(super) const fn new() -> Self {
        Self {
            words: [const { AtomicU16::new(0) }; 16],
            before: Bar::new(),
        }
    }

    pub(super) fn forget(&self) {
        self.before.id.store(0, Ordering::Relaxed);
    }

    fn capture(&self, edits: &Edits, at: Address, width: u8) -> Result<(), Notice> {
        if at.step.saturating_add(width) > 16 {
            return Err(Notice::TooLong);
        }
        let words = edits.capture_bass(at, width).ok_or(Notice::Unsupported)?;
        if words.iter().all(|&word| word == 0) {
            return Err(Notice::Empty);
        }
        for (cell, word) in self.words.iter().zip(words) {
            cell.store(word, Ordering::Relaxed);
        }
        self.before.id.store(at.bar_id(), Ordering::Relaxed);
        Ok(())
    }

    /// The first sounding note is the root even after rotation. Transpose
    /// only the seven pitch bits. Bit 7 ties forward, bits 8..14 hold the
    /// velocity, and bit 15 slides in from the previous pitch.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The pitch difference is in -127..=127 and the selection fits one bar."
    )]
    fn transpose(&self, entry: Entry, key: u8) -> Result<[u16; 16], Notice> {
        let mut words = self.words.each_ref().map(|w| w.load(Ordering::Relaxed));
        let block = &mut words[..usize::from(entry.width)];
        let root = block.iter().find(|&&word| word != 0).ok_or(Notice::Empty)?;
        let offset = i16::from(key) - i16::from(root.to_le_bytes()[0] & 127);
        for word in block.iter_mut().filter(|word| **word != 0) {
            let pitch = i16::from(word.to_le_bytes()[0] & 127) + offset;
            if !(0..=127).contains(&pitch) {
                return Err(Notice::Range);
            }
            *word = (*word & !127) | u16::from(pitch.to_le_bytes()[0]);
        }

        // The source has clean edges. A rotation puts a different pair
        // across the boundary. Break just that link at both ends.
        block.rotate_right(usize::from(entry.rotation));
        block[0] &= !0x8000;
        block[block.len() - 1] &= !0x0080;
        Ok(words)
    }
}

impl Edits {
    /// Reserve the destination and validate the entire transposition before
    /// changing any notes. Latch a new bar's ID only after all writes.
    fn paste(&self, at: Address, entry: Entry, key: u8) -> Result<bool, Notice> {
        let id = at.bar_id();
        if id != self.phrase.before.id.load(Ordering::Relaxed) {
            return Err(Notice::Unsupported);
        }
        let end = at.step.saturating_add(entry.width);
        if end > 16 {
            return Err(Notice::TooLong);
        }
        let words = self.phrase.transpose(entry, key)?;
        let Some(bar) = self.find(id).or_else(|| self.find(0)) else {
            return Ok(false);
        };

        // Checkpoint the raw overrides just before the first successful
        // paste. A zero mask must read through to saved edits again on undo.
        if !entry.can_undo() {
            for (backup, cell) in self.phrase.before.steps.iter().zip(&bar.steps) {
                backup.install(cell.read());
            }
        }
        let cells = &bar.steps[usize::from(at.step)..usize::from(end)];
        for (cell, word) in cells.iter().zip(words) {
            cell.install(Step::from_packed(word, None));
        }
        bar.id.store(id, Ordering::Release);
        Ok(true)
    }

    fn undo_phrase(&self, at: Address) -> bool {
        let id = at.bar_id();
        if id != self.phrase.before.id.load(Ordering::Relaxed) {
            return false;
        }
        let Some(bar) = self.find(id).or_else(|| self.find(0)) else {
            return false;
        };
        let mut live = false;
        for (cell, backup) in bar.steps.iter().zip(&self.phrase.before.steps) {
            let old = backup.read();
            live |= old.edited();
            cell.install(old);
        }
        bar.id.store(if live { id } else { 0 }, Ordering::Release);
        self.phrase.forget();
        true
    }
}

impl Sequencer {
    pub(crate) fn turn_entry(
        &mut self,
        edits: &Edits,
        part: Part,
        [select, third, fourth]: [i8; 3],
        sel: bool,
        saved: &Song,
    ) {
        if self.page != Some(SeqPage::Step)
            || part.is_kit()
            || self.save == SaveStatus::Saving
            || [select, third, fourth] == [0; 3]
        {
            return;
        }
        let old = self.entry;
        self.entry.clear_message();
        if old.active() {
            self.entry.rotation = turn_index(old.rotation, third, usize::from(old.width));
        } else {
            self.entry.stride = old.stride.saturating_add_signed(third).min(15);
            if part == Part::Bass {
                self.entry.width = old.width.saturating_add_signed(fourth).clamp(1, 16);
            }
        }
        if part == Part::Bass
            && select != 0
            && let Some(at) = self.edit_address(part, false, None)
        {
            if select < 0 && sel && old.can_undo() {
                let restored = edits.undo_phrase(at);
                self.entry.leave_bar();
                if restored {
                    self.entry.notice = Some(Notice::Restored);
                }
                self.finish_edit(edits, saved, restored);
                return;
            }
            if select < 0 {
                self.entry.mode = if old.can_undo() {
                    Mode::StepWithUndo
                } else {
                    Mode::Step
                };
                self.entry.rotation = 0;
            } else if !old.active() {
                match edits.phrase.capture(edits, at, self.entry.width) {
                    Ok(()) => self.entry.mode = Mode::Armed,
                    Err(why) => self.entry.notice = Some(why),
                }
            }
        }
        if self.entry != old {
            if matches!(self.save, SaveStatus::Saved | SaveStatus::StopFirst) {
                self.update_edit_status(edits, saved);
            }
            self.full = false;
            self.edit_revision = self.edit_revision.wrapping_add(1);
        }
    }

    #[inline(never)]
    pub(crate) fn write_phrase(&mut self, edits: &Edits, at: Address, key: u8, saved: &Song) {
        match edits.paste(at, self.entry, key) {
            Ok(written) => {
                if written {
                    self.entry.mode = Mode::Writing;
                    self.cursor = at.step.wrapping_add(self.entry.width) & 15;
                }
                self.finish_edit(edits, saved, written);
            }
            Err(why) => {
                self.full = false;
                self.entry.notice = Some(why);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        instrument::GuitarMode,
        panel::Channel,
        sequencer::{bank::SavedSteps, pattern::Slot},
    };
    use wavegraph_dsp::midi::Note;
    use wavegraph_patterns::bank::write_bar;

    fn editor() -> Sequencer {
        let mut seq = Sequencer::INITIAL;
        seq.toggle_page();
        seq.step_edit();
        seq
    }

    fn at(step: u8) -> Address {
        Address {
            part: Part::Bass,
            house_m7: false,
            channel: Channel::One,
            slot: Slot::FIRST,
            bar: 0,
            step,
        }
    }

    fn turn(seq: &mut Sequencer, edits: &Edits, knobs: [i8; 3], sel: bool) {
        seq.turn_entry(edits, Part::Bass, knobs, sel, &Song::INITIAL);
    }

    fn strike(seq: &mut Sequencer, edits: &Edits, pitch: u8) {
        let target = seq.edit_address(Part::Bass, false, None).expect("STEP");
        seq.write_note(
            edits,
            target,
            Note {
                number: pitch,
                velocity: 64,
            },
            false,
            GuitarMode::Slide,
            &Song::INITIAL,
        );
    }

    fn riff(root: u8, fifth: u8, octave: u8) -> [u16; 4] {
        [
            u16::from_le_bytes([root, 119]),
            0,
            u16::from_le_bytes([fifth | 0x80, 76]),
            u16::from_le_bytes([octave, 90 | 0x80]),
        ]
    }

    fn seed(edits: &Edits) {
        for (step, word) in (0..4).zip(riff(38, 45, 50)) {
            assert!(edits.install(at(step), Step::from_packed(word, None)));
        }
    }

    fn bar(edits: &Edits) -> [Step; 16] {
        core::array::from_fn(|i| edits.committed_step(at(u8::try_from(i).expect("step 0..15"))))
    }

    #[test]
    fn four_keys_write_a_bar_then_edit_the_turnaround_and_undo_the_entire_pass() {
        let edits = Edits::new();
        seed(&edits);
        let before = bar(&edits);
        let mut seq = editor();
        seq.transport.toggle();
        turn(&mut seq, &edits, [1, 0, 0], false);
        assert!(seq.entry.active());
        assert!(!seq.entry.can_undo());
        assert_eq!(bar(&edits), before);
        for (key, cursor) in [(38, 4), (41, 8), (43, 12), (45, 0)] {
            strike(&mut seq, &edits, key);
            assert_eq!(seq.cursor, cursor);
        }
        let result = bar(&edits);
        for (block, expected) in result.as_chunks::<4>().0.iter().zip([
            riff(38, 45, 50),
            riff(41, 48, 53),
            riff(43, 50, 55),
            riff(45, 52, 57),
        ]) {
            assert_eq!(*block, expected.map(|word| Step::from_packed(word, None)));
        }
        turn(&mut seq, &edits, [-1, 0, 0], false);
        assert!(!seq.entry.active() && seq.entry.can_undo());
        seq.turn_cursor(-2);
        strike(&mut seq, &edits, 55);
        assert_eq!(edits.step(at(14)).notes().next().expect("G3").number, 55);
        assert_eq!(&bar(&edits)[..14], &result[..14]);
        turn(&mut seq, &edits, [-1, 0, 0], true);
        assert_eq!(bar(&edits), before);
        assert_eq!(seq.save, SaveStatus::Changed);
        assert!(!seq.entry.can_undo());
        assert_eq!(seq.entry.message(), Some("BAR RESTORED        "));
        assert!(seq.transport.playing());
    }

    #[test]
    fn rotation_keeps_the_original_root_and_cuts_the_new_seam() {
        let edits = Edits::new();
        seed(&edits);
        let mut seq = editor();
        turn(&mut seq, &edits, [1, 0, 0], false);
        turn(&mut seq, &edits, [0, 1, 0], false);
        strike(&mut seq, &edits, 41);
        let [first, _, third, fourth] = riff(41, 48, 53);
        let rotated = [fourth & !0x8000, first, 0, third & !0x80];
        assert_eq!(
            &bar(&edits)[..4],
            rotated.map(|n| Step::from_packed(n, None))
        );
        // The clipboard survives an overlapping paste and the original
        // articulation returns when the next copy has no rotation.
        turn(&mut seq, &edits, [0, -1, 0], false);
        strike(&mut seq, &edits, 38);
        assert_eq!(
            &bar(&edits)[4..8],
            riff(38, 45, 50).map(|word| Step::from_packed(word, None))
        );
    }

    #[test]
    fn failed_capture_and_paste_leave_the_destination_and_cursor_alone() {
        let edits = Edits::new();
        seed(&edits);
        let mut seq = editor();
        let before = bar(&edits);
        seq.turn_cursor(1);
        turn(&mut seq, &edits, [1, 0, -3], false);
        assert_eq!(seq.entry.notice, Some(Notice::Empty));
        seq.turn_cursor(-2);
        turn(&mut seq, &edits, [1, 0, 3], false);
        assert_eq!(seq.entry.notice, Some(Notice::TooLong));
        assert!(!seq.entry.active());
        seq.turn_cursor(1);
        turn(&mut seq, &edits, [1, 0, 0], false);
        strike(&mut seq, &edits, 120);
        assert_eq!(seq.entry.notice, Some(Notice::Range));
        assert_eq!(seq.cursor, 0);
        seq.turn_cursor(-1);
        strike(&mut seq, &edits, 60);
        assert_eq!(seq.entry.notice, Some(Notice::TooLong));
        assert_eq!(seq.cursor, 15);
        assert!(!seq.entry.can_undo());
        assert_eq!(bar(&edits), before);
    }

    #[test]
    fn full_pool_cannot_steal_a_bar_or_arm_undo() {
        let edits = Edits::new();
        let note = Step::from_packed(0x603c, None);
        for channel in Channel::ALL {
            for bar in 0..4 {
                assert!(edits.install(
                    Address {
                        part: Part::Mono,
                        channel,
                        bar,
                        ..at(0)
                    },
                    note
                ));
            }
        }
        let mut seq = editor();
        turn(&mut seq, &edits, [1, 0, 0], false);
        assert!(seq.entry.active());
        strike(&mut seq, &edits, 48);
        assert!(seq.full);
        assert_eq!(seq.cursor, 0);
        assert!(!seq.entry.can_undo());
        assert_eq!(bar(&edits), [Step::EMPTY; 16]);
        assert_eq!(
            edits.step(Address {
                part: Part::Mono,
                ..at(0)
            }),
            note
        );
    }

    #[test]
    fn undo_reveals_saved_overrides_and_reclaims_a_new_live_bar() {
        static SAVED: SavedSteps = SavedSteps::new();
        let mut bytes = [0; 64];
        let notes = [0, 0x7026, 0x602d, 0];
        let used = write_bar(
            at(0).bar_id(),
            None,
            |i| Step::from_packed(notes[usize::from(i) % 4], None),
            &mut bytes,
        )
        .expect("one saved bar");
        SAVED.install(&bytes[..used]);
        let edits = Edits::with_saved(&SAVED);
        let before = bar(&edits);
        let mut seq = editor();
        turn(&mut seq, &edits, [1, 0, 0], false);
        strike(&mut seq, &edits, 60);
        assert_eq!(edits.step(at(0)), Step::from_packed(0, None));
        assert_eq!(edits.step(at(1)), Step::from_packed(0x703c, None));
        assert_eq!(edits.step(at(2)), Step::from_packed(0x6043, None));
        turn(&mut seq, &edits, [-1, 0, 0], true);
        assert!(!edits.has_changes());
        assert_eq!(seq.save, SaveStatus::Clean);
        assert_eq!(bar(&edits), before);
    }

    #[test]
    fn stride_wraps_on_success_only_and_does_not_leak_into_kits_or_recording() {
        let edits = Edits::new();
        let mut seq = editor();
        strike(&mut seq, &edits, 44);
        assert_eq!(seq.cursor, 0);
        turn(&mut seq, &edits, [0, 4, 0], false);
        for cursor in [4, 8, 12, 0] {
            strike(&mut seq, &edits, 43);
            assert_eq!(seq.cursor, cursor);
        }
        seq.save = SaveStatus::Saving;
        strike(&mut seq, &edits, 88);
        assert_eq!(seq.cursor, 0);
        assert_eq!(edits.step(at(0)).notes().next().expect("G2").number, 43);
        seq.save = SaveStatus::Changed;
        seq.record();
        assert_eq!(seq.entry, Entry::INITIAL);
        seq.step_edit();
        seq.turn_entry(&edits, Part::Tr909, [1, 4, 1], false, &Song::INITIAL);
        assert_eq!(seq.entry, Entry::INITIAL);
    }
}
