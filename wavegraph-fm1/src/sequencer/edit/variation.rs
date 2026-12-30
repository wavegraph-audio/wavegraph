//! Turn the visible bar into an independent one-bar pattern. Each destination
//! is a complete grid so empty steps also suppress the destination's notes.
use super::{Address, Edits, Ordering, Step, drum_notes, replaces};
use crate::{
    instrument::Part,
    sequencer::{
        BankPosition, SeqPage, Sequencer,
        pattern::{BAR, Slot},
        save::SaveStatus,
        song::Song,
    },
};
use wavegraph_dsp::midi::MidiMessage;
use wavegraph_sequencer::TICKS_PER_STEP;

/// The three lowest black keys in the pattern bank, in order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BankAction {
    New,
    Duplicate,
    Return,
}

impl Sequencer {
    pub(crate) fn can_return(&self, part: Part, house_m7: bool) -> bool {
        self.variation.is_some_and(|(at, _)| {
            at.channel == self.channel
                && at.part == part
                && at.house_m7 == house_m7
                && at.slot == self.slot(self.channel, part)
        })
    }

    // Every slot has a factory clip. Start at 16, leaving the live and queued
    // choices, user edits, loop settings, and scene references intact.
    fn destination(&self, edits: &Edits, source: Address) -> Option<Address> {
        let song = &self.jam.song;
        let channel = source.channel;
        let part = source.part;
        Slot::KEYS.into_iter().rev().find_map(|(_, slot)| {
            let at = Address {
                slot,
                bar: 0,
                ..source
            };
            if slot == source.slot
                || slot == self.slot(channel, part)
                || slot.factory_clip(part, channel, at.house_m7).bars != 1
                || edits.loop_steps(part, channel, slot, at.house_m7) != 16
                || edits.has_bar(at)
                || song
                    .scenes
                    .iter()
                    .chain([&song.take.initial])
                    .any(|s| s.slots()[channel.index()] == slot.index())
            {
                return None;
            }
            Some(at)
        })
    }

    #[inline(never)]
    pub(crate) fn bank_action(
        &mut self,
        action: BankAction,
        edits: &Edits,
        part: Part,
        house_m7: bool,
        sounding: Option<BankPosition>,
        saved: &Song,
    ) {
        if self.page != Some(SeqPage::Pattern) || self.save == SaveStatus::Saving {
            return;
        }
        if action == BankAction::Return {
            if let Some((at, original)) = self.variation
                && self.can_return(part, house_m7)
            {
                // BACK keeps the variation playing until the queued switch.
                // Only a stopped UNDO discards the unsaved copy and its edits.
                if !self.transport.playing() {
                    for step in 0..16 {
                        edits.restore(Address { step, ..at });
                    }
                    // Allocation only takes a full-length slot. Undo also
                    // releases a later loop trim so NEW can reuse that slot.
                    edits
                        .loop_end(part, at.channel, at.slot, house_m7)
                        .store(0, Ordering::Relaxed);
                    self.variation = None;
                    self.finish_edit(edits, saved, true);
                }
                self.choose(part, original);
            }
            return;
        }

        let bank = sounding.unwrap_or(BankPosition {
            slot: self.slot(self.channel, part),
            bar: self.bar,
            step: 0,
            house_m7,
        });
        let source = Address {
            channel: self.channel,
            slot: bank.slot,
            part,
            house_m7: bank.house_m7,
            bar: bank.bar,
            step: 0,
        };
        if let Some(at) = self.destination(edits, source)
            && edits.new_bar(at, (action == BankAction::Duplicate).then_some(source))
        {
            self.variation = Some((at, source.slot));
            self.choose(part, at.slot);
            self.finish_edit(edits, saved, true);
        } else {
            self.full = true;
        }
    }
}

impl Edits {
    /// Build off the audio path and publish once. No edit or selection changes
    /// if the pool is full or an imported bar cannot fit the step editor.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A bar has 128 ticks and each clip contains at most four bars."
    )]
    fn new_bar(&self, at: Address, copy: Option<Address>) -> bool {
        let Some(target) = self.find(0) else {
            return false;
        };
        let part = at.part;
        let blank = Step::from_packed(0, drum_notes(part));
        let mut grid = [blank; 16];
        if let Some(source) = copy {
            let clip = source
                .slot
                .factory_clip(part, source.channel, source.house_m7);
            let bar = source.bar % clip.bars;
            let start = u16::from(bar) * BAR;
            let mut events = clip.events[clip.events.partition_point(|e| e.tick() < start)..]
                .iter()
                .peekable();
            for (step, dest) in (0u8..).zip(&mut grid) {
                let edit = self.committed_step(Address {
                    bar,
                    step,
                    ..source
                });
                if edit.edited() {
                    *dest = edit;
                    // A copied kit step must also replace the untouched lanes.
                    if part.is_kit() {
                        dest.mask = blank.mask;
                    }
                }
                let end = start + (u16::from(step) + 1) * TICKS_PER_STEP;
                while let Some(event) = events.next_if(|e| e.tick() < end) {
                    let MidiMessage::On(note) = event.message() else {
                        continue;
                    };
                    if replaces(edit, part, note.number) {
                        continue;
                    }
                    let lane = if part.is_kit() {
                        let Some(voice) = part.drum(note.number) else {
                            continue;
                        };
                        voice as usize
                    } else {
                        let index = dest.mask.trailing_ones() as usize;
                        if index >= 4 || (index != 0 && !part.is_polyphonic()) {
                            return false;
                        }
                        index
                    };
                    // Two attacks on the same kit lane cannot be represented
                    // by one sixteenth. Leave the source and pool untouched.
                    if dest.notes[lane] != 0 {
                        return false;
                    }
                    dest.mask |= 1 << lane;
                    if part.is_kit() {
                        dest.set_drum_hit(lane, note, true);
                    } else {
                        dest.notes[lane] = u16::from_le_bytes([note.number, note.velocity]);
                    }
                }
            }
        }
        for (cell, step) in target.steps.iter().zip(grid) {
            cell.install(step);
        }
        target.id.store(at.bar_id(), Ordering::Release);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{panel::Channel, sequencer::song::Scene};
    use wavegraph_909::Voice;
    use wavegraph_dsp::midi::Note;

    fn bank() -> Sequencer {
        let mut seq = Sequencer::INITIAL;
        seq.channel = Channel::Four;
        seq.toggle_page();
        seq
    }

    #[test]
    fn copy_the_sounding_bar_then_go_back_and_undo_without_touching_the_source() {
        let mut seq = bank();
        let edits = Edits::new();
        let part = Part::Tr909;
        let original = Address {
            channel: seq.channel,
            part,
            slot: Slot::FIRST,
            bar: 2,
            house_m7: false,
            step: 15,
        };
        let snare = Note {
            number: 38,
            velocity: 111,
        };
        assert!(edits.write(original, snare, false));
        seq.transport.toggle();
        let sounding = BankPosition {
            slot: original.slot,
            bar: original.bar,
            step: original.step,
            house_m7: false,
        };
        seq.choose(part, Slot::at(15));
        seq.jam.song.scenes[0] = Scene::new([0, 0, 0, 14], [true; 4]).expect("scene");
        let saved = seq.jam.song;
        let action = |seq: &mut Sequencer, key| {
            seq.bank_action(key, &edits, part, false, Some(sounding), &saved)
        };
        action(&mut seq, BankAction::Duplicate);
        let slot = seq.slot(seq.channel, part);
        assert_eq!(slot, Slot::at(13));
        let copy = Address {
            slot,
            bar: 0,
            ..original
        };
        let clip = slot.clip(part, seq.channel);
        for step in 0..16 {
            for voice in Voice::ALL {
                assert_eq!(
                    edits.has_hit(&clip, Address { step, ..copy }, Some(voice)),
                    edits.has_hit(
                        &original.slot.clip(part, seq.channel),
                        Address { step, ..original },
                        Some(voice)
                    ),
                );
            }
        }
        assert_eq!(
            edits.step(copy).drum_edit(Voice::Snare as usize).hit(),
            Some(snare)
        );
        assert!(edits.write(copy, snare, true));
        seq.turn_length(&edits, part, false, -3);
        action(&mut seq, BankAction::Return);
        assert_eq!(edits.loop_steps(part, copy.channel, slot, false), 13);
        assert_eq!(seq.slot(seq.channel, part), original.slot);
        assert!(edits.has_bar(copy));
        seq.transport.toggle();
        seq.choose(part, slot);
        seq.channel = Channel::One;
        action(&mut seq, BankAction::Return);
        assert!(edits.has_bar(copy));
        seq.channel = original.channel;
        action(&mut seq, BankAction::Return);
        assert_eq!(edits.loop_steps(part, copy.channel, slot, false), 16);
        assert!(!edits.has_bar(copy));
        assert_eq!(seq.slot(seq.channel, part), original.slot);
        assert_eq!(edits.step(original).notes().next(), Some(snare));
        assert_eq!(seq.save, SaveStatus::Changed);
    }

    #[test]
    fn new_is_silent_and_undo_frees_the_bar() {
        for part in Part::ALL {
            let mut seq = bank();
            let edits = Edits::new();
            let action = |seq: &mut Sequencer, key| {
                seq.bank_action(key, &edits, part, false, None, &Song::INITIAL)
            };
            action(&mut seq, BankAction::New);
            let (at, _) = seq.variation.expect("available slot");
            let clip = at.slot.clip(part, at.channel);
            assert_eq!(clip.bars, 1);
            for step in 0..16 {
                assert!(!edits.has_hit(&clip, Address { step, ..at }, None));
            }
            action(&mut seq, BankAction::Return);
            assert_eq!(seq.save, SaveStatus::Clean);
            assert!(!edits.has_changes());
        }
    }

    #[test]
    fn leave_shortened_patterns_alone_when_allocating_a_variation() {
        let mut seq = bank();
        let edits = Edits::new();
        let part = Part::Tr909;
        let source = Address {
            part,
            channel: seq.channel,
            house_m7: false,
            slot: Slot::FIRST,
            bar: 0,
            step: 0,
        };
        let first = seq.destination(&edits, source).expect("free bar");
        seq.choose(part, first.slot);
        seq.turn_length(&edits, part, false, -3);
        seq.choose(part, source.slot);
        assert_ne!(seq.destination(&edits, source), Some(first));
        assert_eq!(edits.loop_steps(part, seq.channel, first.slot, false), 13);
    }

    #[test]
    fn refuse_occupied_destinations_and_preserve_the_last_copy_on_failure() {
        let mut seq = bank();
        let part = Part::Tr808;
        let edits = Edits::new();
        let new = |seq: &mut Sequencer| {
            seq.bank_action(BankAction::New, &edits, part, false, None, &Song::INITIAL)
        };
        seq.save = SaveStatus::Saving;
        new(&mut seq);
        assert!(!edits.has_changes());
        seq.save = SaveStatus::Clean;
        for _ in 0..16 {
            let old = seq;
            new(&mut seq);
            if seq.full {
                assert_eq!(seq.variation, old.variation);
                assert_eq!(seq.slot(seq.channel, part), old.slot(seq.channel, part));
                assert!(seq.can_return(part, false));
                return;
            }
        }
        unreachable!("all one-bar patterns exhausted")
    }
}
