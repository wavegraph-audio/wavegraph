//! Drum edits work on one sounding lane. Resolve the flash performance and
//! its overrides on the panel, then write only the cells that actually changed.
//! Playback continues to read the same bounded, per-step edit bank.
use super::{
    Address, BAR, Clip, DrumEdit, Edits, MidiMessage, Note, Ordering, Part, Step, TICKS_PER_STEP,
    Voice,
};
use crate::sequencer::{Sequencer, save::SaveStatus, song::Song};
use wavegraph_sequencer::block::Span;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Hit {
    note: Note,
    short: bool,
}

type Row = [Option<Hit>; 16];

impl Edits {
    fn checkpoint(&self, at: Address, extend: bool) -> bool {
        let id = at.bar_id();
        let Some(bar) = self.find(id).or_else(|| self.find(0)) else {
            return false;
        };
        if !extend || self.before.id.load(Ordering::Relaxed) != id {
            self.remember_bar(id, bar);
        }
        true
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Four bars of sixteen steps fit in 512 ticks."
    )]
    fn hit(&self, at: Address, voice: Voice, clip: &Clip) -> Option<Hit> {
        let edit = self.committed_step(at);
        let lane = voice as usize;
        match edit.drum_edit(lane) {
            DrumEdit::Erase => None,
            DrumEdit::Hit(note) => Some(Hit {
                note,
                short: edit.short_gate(lane),
            }),
            DrumEdit::Inherit => {
                // Both factory kits use one two-tick strike per occupied
                // cell. Test the complete banks below to guard that contract.
                let tick = u16::from(at.bar) * BAR + u16::from(at.step) * TICKS_PER_STEP;
                let first = clip.events.partition_point(|e| e.tick() < tick);
                clip.events[first..]
                    .iter()
                    .take_while(|e| e.tick() == tick)
                    .find_map(|e| match e.message() {
                        MidiMessage::On(note) if at.part.drum(note.number) == Some(voice) => {
                            Some(Hit { note, short: true })
                        }
                        _ => None,
                    })
            }
        }
    }

    fn row(&self, at: Address, voice: Voice) -> Row {
        let clip = at.slot.factory_clip(at.part, at.channel, false);
        let mut row = [None; 16];
        for (step, cell) in (0u8..).zip(&mut row) {
            *cell = self.hit(Address { step, ..at }, voice, &clip);
        }
        row
    }

    fn put_hit(&self, at: Address, voice: Voice, hit: Option<Hit>) {
        let mut step = self.committed_step(at);
        match hit {
            Some(hit) => step.set_drum_hit(voice as usize, hit.note, hit.short),
            None => step.set_drum_edit(voice as usize, DrumEdit::Erase),
        }
        let saved = self.saved.map_or(Step::EMPTY, |s| s.step(at));
        // The panel is the sole writer. checkpoint verified the live bar
        // or a free slot for the entire operation before the first write.
        let written = self.store_pad(at, step, saved);
        debug_assert!(written);
    }
}

impl Sequencer {
    pub(in crate::sequencer) fn begin_drum_edit(
        &mut self,
        edits: &Edits,
        at: Address,
        held: bool,
    ) -> bool {
        let ready = edits.checkpoint(at, held && self.drum_gesture);
        self.drum_gesture = held && ready;
        ready
    }

    pub(crate) fn end_drum_gesture(&mut self) {
        self.drum_gesture = false;
    }

    fn drum_target(&self, part: Part) -> Option<(Address, Voice)> {
        Some((self.edit_address(part, false, None)?, self.drum_row(part)?))
    }

    pub(crate) fn drum_lit(&self, edits: &Edits, part: Part, step: u8) -> bool {
        let Some((at, voice)) = self.drum_target(part) else {
            return false;
        };
        let clip = at.slot.factory_clip(part, at.channel, false);
        step < 16 && edits.has_hit(&clip, Address { step, ..at }, Some(voice))
    }

    pub(crate) fn drum_level(&self, edits: &Edits, part: Part) -> Option<u8> {
        let (at, voice) = self.drum_target(part)?;
        let clip = at.slot.factory_clip(part, at.channel, false);
        Some(edits.hit(at, voice, &clip)?.note.velocity)
    }

    pub(crate) fn drum_velocity(
        &mut self,
        edits: &Edits,
        part: Part,
        step: u8,
        delta: i8,
        saved: &Song,
    ) {
        if self.save == SaveStatus::Saving || step >= 16 {
            return;
        }
        let Some((mut at, voice)) = self.drum_target(part) else {
            return;
        };
        at.step = step;
        self.cursor = step;
        let clip = at.slot.factory_clip(part, at.channel, false);
        let Some(mut hit) = edits.hit(at, voice, &clip) else {
            return;
        };
        // MIDI velocity zero is note-off. Leave erasing to a tap.
        let next = hit.note.velocity.saturating_add_signed(delta).clamp(1, 127);
        if next == hit.note.velocity {
            return;
        }
        hit.note.velocity = next;
        let ready = self.begin_drum_edit(edits, at, true);
        if ready {
            edits.put_hit(at, voice, Some(hit));
        }
        self.finish_edit(edits, saved, ready);
    }

    pub(crate) fn rotate_drum(&mut self, edits: &Edits, part: Part, delta: i8, saved: &Song) {
        self.edit_row(edits, part, saved, |row| Span::BAR.rotate(row, delta));
    }

    fn edit_row(&mut self, edits: &Edits, part: Part, saved: &Song, change: impl FnOnce(&mut Row)) {
        if self.save == SaveStatus::Saving {
            return;
        }
        let Some((at, voice)) = self.drum_target(part) else {
            return;
        };
        let before = edits.row(at, voice);
        let mut after = before;
        change(&mut after);
        if before == after {
            return;
        }
        let ready = self.begin_drum_edit(edits, at, false);
        if ready {
            for (step, (old, new)) in (0u8..).zip(before.into_iter().zip(after)) {
                if old != new {
                    edits.put_hit(Address { step, ..at }, voice, new);
                }
            }
        }
        self.finish_edit(edits, saved, ready);
    }

    pub(crate) fn undo_drum(&mut self, edits: &Edits, part: Part, saved: &Song) {
        self.end_drum_gesture();
        if self.save != SaveStatus::Saving
            && let Some((at, _)) = self.drum_target(part)
            && edits.undo_bar(at)
        {
            self.finish_edit(edits, saved, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        panel::Channel,
        sequencer::{
            edit::{GATE, SHORT_GATE, events},
            pattern::Slot,
        },
    };

    fn kit() -> (Sequencer, Part, Edits) {
        let mut seq = Sequencer::INITIAL;
        seq.channel = Channel::Four;
        seq.step_edit();
        (seq, Part::Tr909, Edits::new())
    }

    #[test]
    fn every_factory_drum_cell_is_a_single_grid_hit_with_a_short_gate_or_a_rest() {
        for part in [Part::Tr808, Part::Tr909] {
            for (_, slot) in Slot::KEYS {
                let clip = slot.clip(part, Channel::Four);
                let mut hits = [[None; 6]; 64];
                for event in clip.events {
                    let phase = event.tick() % TICKS_PER_STEP;
                    let step = usize::from(event.tick() / TICKS_PER_STEP);
                    match event.message() {
                        MidiMessage::On(note) => {
                            assert_eq!(phase, 0);
                            let lane = part.drum(note.number).expect("factory pitch") as usize;
                            assert!(hits[step][lane].replace(note.number).is_none());
                        }
                        MidiMessage::Off(pitch) => {
                            assert_eq!(phase, SHORT_GATE);
                            let lane = part.drum(pitch).expect("factory pitch") as usize;
                            assert_eq!(hits[step][lane].take(), Some(pitch));
                        }
                        _ => (),
                    }
                }
                assert_eq!(hits, [[None; 6]; 64]);
            }
        }
    }

    #[test]
    fn one_hold_retains_the_factory_gate_and_undo_restores_the_raw_overrides() {
        let (mut seq, part, edits) = kit();
        let saved = &Song::INITIAL;
        let (at, voice) = seq.drum_target(part).expect("kit");
        assert!(seq.drum_lit(&edits, part, 0));
        let pitch = part.pad_note(voice);
        seq.drum_velocity(&edits, part, 0, -127, saved);
        assert_eq!(seq.drum_level(&edits, part), Some(1));
        seq.drum_velocity(&edits, part, 0, 127, saved);
        seq.drum_velocity(&edits, part, 0, -9, saved);
        assert_eq!(seq.drum_level(&edits, part), Some(118));
        seq.end_drum_gesture();
        let step = edits.step(at);
        assert_eq!(
            events(&step, 0).next(),
            Some(MidiMessage::On(Note {
                number: pitch,
                velocity: 118
            }))
        );
        assert_eq!(
            events(&step, SHORT_GATE).next(),
            Some(MidiMessage::Off(pitch))
        );
        assert_eq!(events(&step, GATE).next(), None);
        seq.undo_drum(&edits, part, saved);
        assert!(!edits.has_changes());
        assert_eq!(edits.step(at), Step::EMPTY);
        seq.undo_drum(&edits, part, saved);
        assert!(!edits.has_changes());
    }

    #[test]
    fn rotation_moves_velocity_pitch_and_gate_without_touching_other_voices() {
        let (mut seq, part, edits) = kit();
        let saved = &Song::INITIAL;
        let (at, _) = seq.drum_target(part).expect("kit");
        let hat = Note {
            number: 44,
            velocity: 57,
        };
        assert!(edits.write(at, hat, false));
        seq.drum_voice = Voice::ClosedHat;
        let voices = || Voice::ALL.map(|v| edits.row(at, v));
        let before = voices();
        let mut expected = before;
        expected[Voice::ClosedHat as usize].rotate_left(1);
        seq.rotate_drum(&edits, part, -1, saved);
        assert_eq!(voices(), expected);
        let step = edits.step(Address { step: 15, ..at });
        assert!(events(&step, GATE).any(|m| m == MidiMessage::Off(44)));
        seq.rotate_drum(&edits, part, 16, saved);
        seq.undo_drum(&edits, part, saved);
        assert_eq!(voices(), before);
        assert_eq!(
            edits.step(at).drum_edit(Voice::ClosedHat as usize),
            DrumEdit::Hit(hat)
        );
    }

    #[test]
    fn adding_and_turning_a_hit_is_one_gesture_and_saving_closes_undo() {
        let (mut seq, part, edits) = kit();
        let saved = &Song::INITIAL;
        let step = (0..16)
            .find(|&s| !seq.drum_lit(&edits, part, s))
            .expect("gap");
        seq.toggle_drum_step(&edits, part, step, 80, false, saved);
        seq.drum_velocity(&edits, part, step, 3, saved);
        assert_eq!(seq.drum_level(&edits, part), Some(83));
        seq.end_drum_gesture();
        seq.undo_drum(&edits, part, saved);
        assert!(!edits.has_changes());

        seq.toggle_drum_step(&edits, part, step, 80, false, saved);
        seq.end_drum_gesture();
        seq.drum_velocity(&edits, part, step, 3, saved);
        edits.saved();
        seq.undo_drum(&edits, part, saved);
        assert!(!edits.has_changes());
    }
}
