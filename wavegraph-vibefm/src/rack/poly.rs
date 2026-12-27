//! The sequencer and external port follow a single root. The internal bank
//! hears either all held pitches or a chord built on that root. Reconcile
//! by pitch before the next span so a reassigned key cannot strand a gate.
use super::{Line, Melodic, NoteChange, mono};
use crate::{
    poly::{Chord, Key, Keys, VOICES},
    synth::Patch,
};
use wavegraph_core::{Tuning, midi::Note, sample::I24};
use wavegraph_polysynth::{Message, Polysynth};

pub(super) struct Poly<'a> {
    tuning: &'a Tuning,
    bank: Polysynth<'a, VOICES>,
    patch: Patch,
    chord: Chord,
    gates: Keys,
}

impl<'a> Poly<'a> {
    pub(super) fn new(tuning: &'a Tuning, patch: Patch) -> Self {
        let mut bank = Polysynth::new_with_idle_suspension(tuning);
        patch.apply_poly(None, &mut bank);
        Self {
            tuning,
            bank,
            patch,
            chord: Chord::Off,
            gates: [None; VOICES],
        }
    }

    pub(super) fn set_patch(&mut self, patch: Patch) {
        patch.apply_poly(Some(self.patch), &mut self.bank);
        self.patch = patch;
    }

    pub(super) fn pitches(&self) -> [Option<u8>; VOICES] {
        self.gates.map(|key| key.map(|k| k.note.number))
    }

    pub(super) fn render(&mut self, output: &mut [I24]) {
        mono(&mut self.bank, output);
        // At full velocity the voice peaks below 1/16. Four six-note
        // chords with aligned peaks reach 24/16 before the mixer's one-bit
        // pad, or 3/4 after it. A 5/4 boost keeps the sum below 15/16.
        for sample in output {
            let pcm = sample.inner();
            *sample = I24::from_pcm_i32(pcm.saturating_add(pcm >> 2));
        }
    }

    fn reconcile(&mut self, next: Keys, retrigger: impl Fn(Key, Key) -> bool) {
        // Release departed pitches first. This makes their slots available
        // for the incoming notes without stealing a still-held common tone.
        for old in self.gates.into_iter().flatten() {
            if !next
                .iter()
                .flatten()
                .any(|k| k.note.number == old.note.number)
            {
                self.bank.apply(Message::NoteOff(old.note.number));
            }
        }

        // Live snapshots list the newest key first. Strike it last so the
        // allocator sees the same order even after several publications.
        for key in next.into_iter().rev().flatten() {
            let old = self
                .gates
                .iter()
                .flatten()
                .find(|k| k.note.number == key.note.number);
            if old.is_none_or(|prev| retrigger(*prev, key)) {
                self.bank.apply(Message::NoteOn {
                    note: key.note.number,
                    velocity: key.note.velocity,
                });
            }
        }
        self.gates = next;
    }

    fn harmonize(&mut self, root: Key, slide: bool) {
        let notes = self.chord.notes(root.note);
        let next = notes.map(|note| note.map(|note| Key { note, ..root }));
        // A tied step keeps common tones, a new attack restrikes them.
        self.reconcile(next, |_, _| !slide);
    }
}

impl Melodic for Poly<'_> {
    fn strike(&mut self, note: Note, slide: bool, _: Option<Note>) {
        self.harmonize(Key { note, attack: 0 }, slide);
    }

    fn release(&mut self, _: u8) {
        self.reconcile([None; VOICES], |_, _| false);
    }

    fn reset(&mut self) {
        // Stop all release tails, retaining both the patch and performance mode.
        *self = Self {
            chord: self.chord,
            ..Self::new(self.tuning, self.patch)
        };
    }
}

impl Line<Poly<'_>> {
    pub(super) fn keys(
        &mut self,
        keys: Keys,
        chord: Chord,
        slide: bool,
        silence: bool,
    ) -> Option<NoteChange> {
        let old_mode = core::mem::replace(&mut self.model.chord, chord);
        let Some(root) = keys[0] else {
            if let Some(old) = self.live {
                return self.release_live(old.number, silence);
            }
            if chord != old_mode
                && let Some(note) = self.clip
            {
                self.model.strike(note, true, Some(note));
            }
            return None;
        };

        let old = self.live.replace(root.note);
        let restrike = old.is_some_and(|n| n.number == root.note.number)
            && self.model.gates[0].is_some_and(|k| k.attack != root.attack);
        let changed = old != self.live || restrike;
        let slide = slide && old.is_some() && !restrike;
        if chord == Chord::Off {
            // The attack counter belongs to a pitch, not its position in the
            // list. A lower key can be restruck while the root stays put.
            self.model.reconcile(keys, |prev, key| {
                old.is_none()
                    || (old_mode == Chord::Off && prev.attack != key.attack)
                    || (restrike && key.note.number == root.note.number)
            });
        } else {
            self.model.harmonize(root, !changed || slide);
        }
        changed.then_some(NoteChange::Play {
            note: root.note,
            slide,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instrument::Instrument, rack::Rack};
    use wavegraph_core::{midi::MidiMessage, sample::FromSample};

    fn key(number: u8) -> Key {
        Key {
            note: Note {
                number,
                velocity: 112,
            },
            attack: 1,
        }
    }

    #[test]
    fn six_gates_match_the_bank_through_restrikes_release_and_stealing() {
        for (rate, hz) in [(44_100., 44_100), (48_000., 48_000), (96_000., 96_000)] {
            let mut storage = None;
            let mut rack = Rack::with_tuning(rate, (), &mut storage);
            rack.assign(1, Instrument::Poly, 0);
            let clock = Tuning::new(hz, 1).expect("test clock");
            let mut bank = Polysynth::new_with_idle_suspension(&clock);
            Patch::poly().apply_poly(None, &mut bank);
            let compare = |rack: &mut Rack, bank: &mut Polysynth<'_, VOICES>| {
                // Compare both the direct stem and the one-bit-padded bus.
                let mut expected = [I24::SILENCE; 127];
                let mut mixed = [0.; 127];
                mono(bank, &mut expected);
                let dry = expected.map(|s| I24::from_pcm_i32(s.inner().saturating_mul(5) >> 2));
                rack.render_with_tap(&mut mixed, 1, |stem| assert_eq!(stem, dry));
                assert_eq!(
                    mixed.map(f32::to_bits),
                    dry.map(|s| f32::from_sample(I24::from_pcm_i32(s.inner() >> 1)).to_bits())
                );
                assert!(expected.iter().any(|s| *s != I24::SILENCE));
            };

            let mut notes = [77, 74, 70, 67, 63, 60].map(|n| Some(key(n)));
            rack.poly_keys(1, notes, Chord::Off, false, false);
            for note in [60, 63, 67, 70, 74, 77] {
                bank.apply(Message::NoteOn {
                    note,
                    velocity: 112,
                });
            }
            for _ in 0..10 {
                compare(&mut rack, &mut bank);
            }

            // Replace just the oldest pitch. The other five continue
            // unaffected, including their oscillator and envelope states.
            notes.rotate_right(1);
            notes[0] = Some(key(79));
            rack.poly_keys(1, notes, Chord::Off, true, false);
            bank.apply(Message::NoteOff(60));
            bank.apply(Message::NoteOn {
                note: 79,
                velocity: 112,
            });
            compare(&mut rack, &mut bank);

            // A new attack coalesced with the previous release must still
            // reach its own voice when the latest root is unchanged.
            notes[0].as_mut().expect("root").attack = 2;
            rack.poly_keys(1, notes, Chord::Off, false, false);
            bank.apply(Message::NoteOn {
                note: 79,
                velocity: 112,
            });
            compare(&mut rack, &mut bank);

            rack.poly_keys(1, [None; VOICES], Chord::Off, false, false);
            for note in [79, 77, 74, 70, 67, 63] {
                bank.apply(Message::NoteOff(note));
            }
            compare(&mut rack, &mut bank);
            rack.stop();
            let mut out = [1.; 256];
            rack.render(&mut out);
            assert_eq!(out, [0.; 256]);
        }
    }

    #[test]
    fn four_aligned_full_velocity_chords_have_mixer_headroom() {
        use crate::synth::Page;
        let mut rack = Rack::new(48_000.);
        let mut patch = Patch::poly();
        patch.select(Page::Tone, 3);
        patch.set(Page::Tone, 0, u8::MAX);
        patch.set(Page::Amp, 2, 100);
        let mut root = key(48);
        root.note.velocity = 127;
        let mut notes = [None; VOICES];
        notes[0] = Some(root);
        for ch in 0..4 {
            rack.assign(ch, Instrument::Poly, 0);
            rack.set_poly(ch, patch);
            rack.poly_keys(ch, notes, Chord::Minor11, false, false);
            assert_eq!(rack.poly_notes(ch).iter().flatten().count(), VOICES);
        }
        let mut peak = 0.0_f32;
        for _ in 0..64 {
            let mut block = [0.; 128];
            rack.render(&mut block);
            for sample in block {
                peak = peak.max(sample.abs());
            }
        }
        assert!(peak > 0.8 && peak < 0.9375, "peak {peak}");
    }

    #[test]
    fn a_tied_pattern_can_be_revoiced_while_keys_override_it() {
        let tuning = Tuning::new(48_000, 1).expect("test clock");
        let mut line = Line::new(Poly::new(&tuning, Patch::poly()));
        let empty = [None; VOICES];
        line.keys(empty, Chord::Minor11, false, false);
        line.clip_event(MidiMessage::On(key(60).note));
        assert_eq!(line.model.pitches(), [60, 63, 67, 70, 74, 77].map(Some));
        let mut held = empty;
        held[0] = Some(key(72));
        held[1] = Some(key(69));
        line.keys(held, Chord::Off, false, false);
        line.clip_event(MidiMessage::On(key(62).note));
        line.clip_event(MidiMessage::Off(60));
        assert_eq!(
            line.model.pitches(),
            [Some(72), Some(69), None, None, None, None]
        );
        line.keys(held, Chord::Major, true, false);
        assert_eq!(
            line.model.pitches(),
            [Some(72), Some(76), Some(79), None, None, None]
        );
        line.keys(empty, Chord::Major, false, false);
        assert_eq!(
            line.model.pitches(),
            [Some(62), Some(66), Some(69), None, None, None]
        );
        line.keys(empty, Chord::Minor11, false, false);
        assert_eq!(line.model.pitches(), [62, 65, 69, 72, 76, 79].map(Some));
        line.clip_event(MidiMessage::Control(123, 0));
        assert_eq!(line.model.pitches(), [None; VOICES]);
    }
}
