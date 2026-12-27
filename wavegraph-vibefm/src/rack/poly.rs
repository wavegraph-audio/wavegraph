//! The external MIDI and CV port follows the root. The internal bank
//! plays literal sequencer voicings, held keys, or a one-key chord.
//! Reconcile by pitch before the next span to avoid stranded gates.
use super::{Line, Melodic, NoteChange, Strike, mono};
use crate::{
    poly::{Chord, Key, Keys, VOICES},
    supersaw::Patch as SawPatch,
    synth::Patch,
};
use wavegraph_core::{Tuning, midi::Note, sample::I24};
use wavegraph_guitar::{GuitarVoices, Message as GuitarMessage, Params as GuitarPatch};
use wavegraph_hoover::{HooverVoices, Message as HooverMessage, Patch as HooverPatch};
use wavegraph_polysynth::{Message, Polysynth};
use wavegraph_supersaw::{Message as SawMessage, SupersawVoices};

pub(super) type Guitar = Option<GuitarVoices<VOICES>>;
pub(super) type Hoover<'a> = HooverVoices<'a, VOICES>;
pub(super) type Saw<'a> = SupersawVoices<'a, VOICES>;
pub(super) type Synth<'a> = Polysynth<'a, VOICES>;

/// Keep the instrument's allocator and signal path intact. The rack sends
/// gate changes by pitch and leaves assignment and release tails to the bank.
pub(super) trait Bank: Sized {
    type Clock: Copy;
    type Program: Copy;
    fn start(clock: Self::Clock) -> Self;
    fn program(&mut self, old: Option<Self::Program>, new: Self::Program);
    fn press(&mut self, note: Note);
    fn release(&mut self, pitch: u8);
    fn glide(&mut self, _note: Note) -> bool {
        false
    }
    fn reset(&mut self, clock: Self::Clock, patch: Self::Program) {
        *self = Self::start(clock);
        self.program(None, patch);
    }
}

impl<'a> Bank for Synth<'a> {
    type Clock = &'a Tuning;
    type Program = Patch;

    fn start(tuning: &'a Tuning) -> Self {
        Self::new_with_idle_suspension(tuning)
    }
    fn program(&mut self, old: Option<Patch>, new: Patch) {
        new.apply_poly(old, self);
    }
    fn press(&mut self, note: Note) {
        self.apply(Message::NoteOn {
            note: note.number,
            velocity: note.velocity,
        });
    }
    fn release(&mut self, pitch: u8) {
        self.apply(Message::NoteOff(pitch));
    }
}

impl<'a> Bank for Saw<'a> {
    type Clock = &'a Tuning;
    type Program = SawPatch;

    fn start(tuning: &'a Tuning) -> Self {
        Self::new(tuning)
    }
    fn program(&mut self, old: Option<SawPatch>, new: SawPatch) {
        new.program(old, self);
    }
    fn press(&mut self, note: Note) {
        self.apply(SawMessage::NoteOn {
            note: note.number,
            velocity: note.velocity,
        });
    }
    fn release(&mut self, pitch: u8) {
        self.apply(SawMessage::NoteOff(pitch));
    }
}

impl<'a> Bank for Hoover<'a> {
    type Clock = &'a Tuning;
    type Program = HooverPatch;

    fn start(tuning: &'a Tuning) -> Self {
        Self::new(tuning)
    }
    fn program(&mut self, _: Option<HooverPatch>, new: HooverPatch) {
        self.apply(HooverMessage::Patch(new));
    }
    fn press(&mut self, note: Note) {
        self.apply(HooverMessage::NoteOn {
            note: note.number,
            velocity: note.velocity,
        });
    }
    fn release(&mut self, pitch: u8) {
        self.apply(HooverMessage::NoteOff(pitch));
    }
}

// A 3.2 kHz transport test clock is valid for the rest of the rack but
// outside the string model's 8..192 kHz range. Leave only Guitar silent
// if its constructor rejects the host clock.
impl Bank for Guitar {
    type Clock = u32;
    type Program = GuitarPatch;

    fn start(hz: u32) -> Self {
        let mut bank = GuitarVoices::new(hz)?;
        // Average a full chord before Q23 conversion. Four identical
        // strips and the mixer's one-bit pad give 4 / (2 * 6) = 1/3
        // of the raw chord peak. The full-velocity test below measures
        // this margin for each preset, including the bass attack.
        bank.set_output_gain(1. / 6.);
        Some(bank)
    }
    fn program(&mut self, _: Option<GuitarPatch>, new: GuitarPatch) {
        if let Some(bank) = self {
            bank.apply(GuitarMessage::Program(new));
        }
    }
    fn press(&mut self, note: Note) {
        if let Some(bank) = self {
            bank.apply(GuitarMessage::note_on(note, false));
        }
    }
    fn release(&mut self, pitch: u8) {
        if let Some(bank) = self {
            bank.apply(GuitarMessage::NoteOff(pitch));
        }
    }
    fn glide(&mut self, note: Note) -> bool {
        if let Some(bank) = self {
            bank.apply(GuitarMessage::note_on(note, true));
        }
        true
    }
    fn reset(&mut self, _: u32, _: GuitarPatch) {
        // Disarm the strings in place. Keep the gain and patch, and avoid
        // rebuilding all 24 delay lines on the audio callback's stack.
        if let Some(bank) = self {
            bank.apply(GuitarMessage::Reset);
        }
    }
}

pub(super) struct Poly<B: Bank> {
    clock: B::Clock,
    bank: B,
    patch: B::Program,
    chord: Chord,
    gates: Keys,
}

impl<B: Bank> Poly<B> {
    pub(super) fn new(clock: B::Clock, patch: B::Program) -> Self {
        let mut bank = B::start(clock);
        bank.program(None, patch);
        Self {
            clock,
            bank,
            patch,
            chord: Chord::Off,
            gates: [None; VOICES],
        }
    }

    pub(super) fn set_patch(&mut self, patch: B::Program) {
        self.bank.program(Some(self.patch), patch);
        self.patch = patch;
    }

    pub(super) fn pitches(&self) -> [Option<u8>; VOICES] {
        self.gates.map(|key| key.map(|k| k.note.number))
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
                self.bank.release(old.note.number);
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
                self.bank.press(key.note);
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

impl Poly<Synth<'_>> {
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
}

impl Poly<Saw<'_>> {
    pub(super) fn render(&mut self, output: &mut [I24]) {
        mono(&mut self.bank, output);
        // The bank can reach full scale. Divide by two here and by two
        // in the mixer so four identical strips fit the output range.
        for sample in output {
            *sample = I24::from_pcm_i32(sample.inner() >> 1);
        }
    }
}

impl Poly<Guitar> {
    pub(super) fn render(&mut self, output: &mut [I24]) {
        if let Some(bank) = &mut self.bank {
            bank.render(output);
        } else {
            output.fill(I24::SILENCE);
        }
    }
}

impl Poly<Hoover<'_>> {
    pub(super) fn render_mid_side(&mut self, mid: &mut [I24], side: &mut [I24]) {
        self.bank.process_mid_side(mid, side, &[]);
        // The ensemble already limits L and R to unity. Four aligned
        // strips can reach 4 before the mixer's one-bit pad. Take one
        // more bit here, identically on both paths, to preserve width.
        for sample in mid.iter_mut().chain(side) {
            *sample = I24::from_pcm_i32(sample.inner() >> 1);
        }
    }
}

impl<B: Bank> Melodic for Poly<B> {
    fn strike(&mut self, attack: Strike, slide: bool, _: Option<Note>) {
        // A single tied string can glide to the next pitch. At a chord
        // boundary the identity of the moving string is ambiguous. Keep
        // common pitches running and pluck only the new keys instead.
        if slide
            && self.chord == Chord::Off
            && attack.voicing[1].is_none()
            && self.gates[1].is_none()
            && self.gates[0].is_some_and(|k| k.note.number != attack.root.number)
            && self.bank.glide(attack.root)
        {
            self.gates[0] = Some(Key {
                note: attack.root,
                attack: 0,
            });
            return;
        }
        if attack.voicing[0].is_some() {
            // Literal pitches already include the bass and each velocity.
            // Reapplying a one-key shape would lose inversions and voicings.
            let keys = attack
                .voicing
                .map(|n| n.map(|note| Key { note, attack: 0 }));
            self.reconcile(keys, |_, _| !slide);
        } else {
            self.harmonize(
                Key {
                    note: attack.root,
                    attack: 0,
                },
                slide,
            );
        }
    }

    fn release(&mut self, _: u8) {
        self.reconcile([None; VOICES], |_, _| false);
    }

    fn reset(&mut self) {
        // Stop all release tails, retaining both the patch and performance mode.
        self.gates.fill(None);
        self.bank.reset(self.clock, self.patch);
    }
}

impl<B: Bank> Line<Poly<B>> {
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
                && let Some(attack) = self.clip
            {
                self.model.strike(attack, true, Some(attack.root));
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
    use crate::{
        edit::{BassEdit, Edit, Voicing},
        instrument::Instrument,
        output::Output,
        rack::Rack,
    };
    use wavegraph_core::{midi::MidiMessage, sample::FromSample};
    use wavegraph_sequencer::Transport;

    fn key(number: u8) -> Key {
        Key {
            note: Note {
                number,
                velocity: 112,
            },
            attack: 1,
        }
    }

    fn chord<const N: usize>(pitches: [(u8, u8); N], gate: u8, slide: bool) -> Edit {
        assert!((1..=VOICES).contains(&N));
        let notes: Voicing = core::array::from_fn(|i| {
            pitches
                .get(i)
                .map(|&(number, velocity)| Note { number, velocity })
        });
        Edit::SILENT_BASS
            .with_bass(BassEdit::Play {
                note: notes[0].expect("root"),
                gate,
                slide,
            })
            .with_voicing(notes)
    }

    #[test]
    fn explicit_steps_ignore_shape_and_restore_the_latched_chord_after_live_keys() {
        let mut rack = Rack::new(48_000.);
        rack.assign(0, Instrument::Poly, 0);
        let mut pattern = [Edit::SILENT_BASS; 64];
        pattern[0] = chord(
            [
                (35, 110),
                (45, 64),
                (57, 71),
                (68, 101),
                (79, 88),
                (97, 125),
            ],
            8,
            true,
        );
        pattern[1] = chord([(53, 97)], 2, false);
        rack.sequence.set_pattern(0, 0, &pattern);
        rack.poly_keys(0, [None; VOICES], Chord::Minor11, false, false);
        let mut transport = Transport::new(120);
        transport.toggle();
        rack.sequence.transport(transport);
        rack.render(&mut [0.; 128]);
        let literal = [35, 45, 57, 68, 79, 97].map(Some);
        assert_eq!(rack.poly_notes(0), literal);
        let mut live = [None; VOICES];
        live[0] = Some(key(72));
        rack.poly_keys(0, live, Chord::Major, false, false);
        assert_eq!(
            rack.poly_notes(0),
            [Some(72), Some(76), Some(79), None, None, None]
        );

        // An edit during this gate only takes effect on the next visit.
        pattern[0] = Edit::SILENT_BASS;
        rack.sequence.set_pattern(0, 0, &pattern);
        rack.poly_keys(0, [None; VOICES], Chord::Major, false, false);
        assert_eq!(rack.poly_notes(0), literal);

        // At 120 BPM a sixteenth spans 6000 frames. The single note on
        // step two is an explicit voicing even when MAJ is selected.
        rack.render(&mut [0.; 6000 - 128]);
        assert_eq!(rack.poly_notes(0), literal);
        rack.render(&mut [0.; 1500]);
        assert_eq!(rack.poly_notes(0), [Some(53), None, None, None, None, None]);
        rack.render(&mut [0.; 1]);
        assert_eq!(rack.poly_notes(0), [None; VOICES]);
    }

    #[test]
    fn guitar_picks_six_independent_strings_and_slides_only_between_single_notes() {
        let mut rack = Rack::new(48_000.);
        rack.assign(0, Instrument::Guitar, 0);
        let mut patch = GuitarPatch::BASS;
        patch.bend.depth = 2;
        rack.set_guitar(0, patch);
        let mut reference = GuitarVoices::<6>::new(48_000).expect("studio clock");
        reference.apply(GuitarMessage::Program(patch));
        reference.set_output_gain(1. / 6.);

        // First tie changes pitch on one ringing string. The second keeps
        // that pitch and adds five new keys after recalling a softer patch.
        let mut pattern = [Edit::SILENT_BASS; 64];
        pattern[0] = chord([(33, 121)], 8, true);
        pattern[1] = chord([(40, 74)], 8, true);
        pattern[2] = chord(
            [(40, 74), (47, 84), (52, 92), (55, 117), (59, 102), (64, 96)],
            3,
            false,
        );
        rack.sequence.set_pattern(0, 0, &pattern);
        let mut transport = Transport::new(120);
        transport.toggle();
        rack.sequence.transport(transport);
        reference.apply(GuitarMessage::NoteOn {
            note: 33,
            velocity: 121,
        });

        // At 120 BPM each sixteenth lasts 6000 frames. A 127-frame callback
        // crosses both boundaries and the gate-off at 12000 + 3 * 750.
        let mut frame = 0;
        for i in 0..125 {
            if i == 64 {
                rack.set_guitar(0, GuitarPatch::NYLON);
                reference.apply(GuitarMessage::Program(GuitarPatch::NYLON));
            }
            let mut mixed = [0.; 127];
            rack.render_with_tap(&mut mixed, 0, |stem| {
                for &sample in stem {
                    match frame {
                        6000 => reference.apply(GuitarMessage::Slide {
                            note: 40,
                            velocity: 74,
                        }),
                        12000 => {
                            for (note, velocity) in
                                [(64, 96), (59, 102), (55, 117), (52, 92), (47, 84)]
                            {
                                reference.apply(GuitarMessage::NoteOn { note, velocity });
                            }
                        }
                        14250 => reference.apply(GuitarMessage::AllNotesOff),
                        _ => {}
                    }
                    let mut expected = [I24::SILENCE];
                    reference.render(&mut expected);
                    assert_eq!(sample, expected[0], "guitar at frame {frame}");
                    frame += 1;
                }
            });
            if (12001..=14250).contains(&frame) {
                assert_eq!(rack.poly_notes(0), [40, 47, 52, 55, 59, 64].map(Some));
            }
        }
        assert_eq!(rack.poly_notes(0), [None; VOICES]);
    }

    #[test]
    fn four_aligned_guitar_chords_have_mixer_headroom_for_all_three_tones() {
        let mut rack = Rack::new(48_000.);
        let keys = [64, 59, 55, 52, 47, 40].map(|n| {
            let mut k = key(n);
            k.note.velocity = 127;
            Some(k)
        });
        for preset in wavegraph_guitar::PRESETS {
            for ch in 0..4 {
                rack.assign(ch, Instrument::Guitar, 0);
                rack.set_guitar(ch, preset.params);
                rack.poly_keys(ch, keys, Chord::Off, false, false);
            }
            let mut peak = 0.0_f32;
            for _ in 0..128 {
                let mut block = [0.; 128];
                rack.render(&mut block);
                for sample in block {
                    peak = peak.max(sample.abs());
                }
            }
            assert!(
                peak > 0.05 && peak < 0.895,
                "{:?} peak {peak}",
                preset.params.tone
            );
            rack.stop();
        }
    }

    #[test]
    fn hoover_tied_chords_match_a_stereo_reference_through_gate_off_and_mute() {
        let mut rack = Rack::new(48_000.);
        rack.assign(0, Instrument::Hoover, 0);
        for ch in 1..4 {
            rack.gain(ch, 0);
        }
        let mut pattern = [Edit::SILENT_BASS; 64];
        pattern[0] = chord([(41, 115), (47, 66), (60, 92), (78, 80)], 8, true);
        pattern[1] = chord([(47, 66), (51, 91), (78, 80), (80, 106)], 3, false);
        rack.sequence.set_pattern(0, 0, &pattern);
        let mut transport = Transport::new(120);
        transport.toggle();
        rack.sequence.transport(transport);

        let tuning = Tuning::new(48_000, 1).expect("test clock");
        let mut reference = Hoover::new(&tuning);
        // The lowest note takes priority and enters the bank last.
        for (note, velocity) in [(78, 80), (60, 92), (47, 66), (41, 115)] {
            reference.apply(HooverMessage::NoteOn { note, velocity });
        }
        let mut wide = false;
        let mut frame = 0;
        // Both the tie at 6000 frames and the next gate-off three ticks
        // later (3 * 750) fall inside one of these odd-length blocks.
        for _ in 0..72 {
            let mut left = [0.; 127];
            let mut right = [0.; 127];
            let mut stem = [I24::SILENCE; 127];
            let mut pos = 0_usize;
            rack.render_stereo_with_tap(&mut left, &mut right, 0, |mid| {
                let end = pos.checked_add(mid.len()).expect("one host callback");
                stem[pos..end].copy_from_slice(mid);
                pos = end;
            });
            assert_eq!(pos, left.len());
            for i in 0..left.len() {
                if frame == 6000 {
                    // Keep both common tones running across the tie.
                    for note in [41, 60] {
                        reference.apply(HooverMessage::NoteOff(note));
                    }
                    for (note, velocity) in [(80, 106), (51, 91)] {
                        reference.apply(HooverMessage::NoteOn { note, velocity });
                    }
                } else if frame == 8250 {
                    for note in [47, 51, 78, 80] {
                        reference.apply(HooverMessage::NoteOff(note));
                    }
                }
                let [l, r] = reference.stereo_frame();
                let mid = I24::from_sample((l + r) * 0.5).inner() >> 1;
                assert_eq!(stem[i].inner(), mid, "frame {frame}");
                // One bit of headroom on the strip and one on the bus.
                // Allow the Q23 rounding of mid, side, and the dry bus.
                assert!(
                    (left[i] - l * 0.25).abs() <= 3. / 8_388_608.,
                    "left frame {frame}"
                );
                assert!(
                    (right[i] - r * 0.25).abs() <= 3. / 8_388_608.,
                    "right frame {frame}"
                );
                wide |= (left[i] - right[i]).abs() > 0.001;
                frame += 1;
            }
        }
        assert!(wide);
        assert_eq!(rack.poly_notes(0), [None; VOICES]);
        rack.gain(0, 0);
        let mut left = [1.; 128];
        let mut right = [1.; 128];
        let mut tail = false;
        let peaks = rack.render_stereo_with_tap(&mut left, &mut right, 0, |stem| {
            tail |= stem.iter().any(|s| *s != I24::SILENCE);
        });
        assert!(tail);
        assert_eq!(peaks, [0; 4]);
        assert_eq!(left, [0.; 128]);
        assert_eq!(right, [0.; 128]);
    }

    #[test]
    fn supersaw_strip_matches_six_voices_across_live_program_changes() {
        let mut rack = Rack::new(48_000.);
        rack.assign(1, Instrument::Supersaw, 0);
        let tuning = Tuning::new(48_000, 1).expect("studio clock");
        let mut bank = Saw::new(&tuning);
        SawPatch::INITIAL.program(None, &mut bank);
        let notes = [77, 74, 70, 67, 63, 60].map(|n| Some(key(n)));
        rack.poly_keys(1, notes, Chord::Off, false, false);
        for note in [60, 63, 67, 70, 74, 77] {
            bank.apply(SawMessage::NoteOn {
                note,
                velocity: 112,
            });
        }
        let mut last = SawPatch::INITIAL;
        for (_, patch) in SawPatch::PRESETS {
            rack.set_supersaw(1, patch);
            patch.program(Some(last), &mut bank);
            last = patch;
            let mut expected = [I24::SILENCE; 127];
            mono(&mut bank, &mut expected);
            let dry = expected.map(|s| I24::from_pcm_i32(s.inner() >> 1));
            assert!(dry.iter().any(|s| *s != I24::SILENCE));
            rack.render_with_tap(&mut [0.; 127], 1, |stem| assert_eq!(stem, dry));
        }
    }

    #[test]
    fn six_gates_match_the_bank_through_restrikes_release_and_stealing() {
        for (rate, hz) in [(44_100., 44_100), (48_000., 48_000), (96_000., 96_000)] {
            let mut storage = None;
            let mut rack = Rack::with_output(rate, Output::new(()), &mut storage);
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
        let mut line = Line::new(Poly::<Polysynth<'_, VOICES>>::new(&tuning, Patch::poly()));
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
