//! Exercise the same input snapshots, panel edits, and mode messages as the firmware.

use super::*;
use crate::panel::{MemoryFeedback, MemoryView};
use fm1::trs_midi::midly::stream::MidiStream;

impl<const N: usize> Keyboard<N> {
    fn voice_edit(&mut self, select: i8, algorithm: i8, knobs: [i8; 4]) -> MemoryView {
        let channel = self.nav.focus;
        self.keys.edit_voices(
            channel,
            &mut self.tracks[channel.index()],
            select,
            algorithm,
            false,
            knobs,
        );
        self.keys.memory.view()
    }
}

const LEARN: [i8; 4] = [0, 0, 0, 1];
const RECALL: [i8; 4] = [0, 0, 0, -1];

#[test]
fn mixed_live_inputs_learn_once_per_pitch_and_ignore_the_latched_arp() {
    let mut k = Keyboard::<3>::new();
    k.tracks[0].reassign(Channel::One, Assignment::new(Part::Hoover));
    k.keys.set_latch(Channel::One, true);
    k.press(note(67, 110));
    k.press(note(50, 60));
    k.release(50);
    k.keys
        .midi(Channel::One, MidiAction::On(note(67, 40)), &mut k.tracks[0]);
    k.keys
        .midi(Channel::Two, MidiAction::On(note(40, 40)), &mut k.tracks[1]);
    MidiStream::new().feed(&[0x90, 63, 80, 60, 100, 70, 90], |event| {
        k.keys.trs(&mut k.tracks, event)
    });
    k.snapshot();
    let before = k.tracks[0];
    let arp = k.keys.chord(Channel::One).clone();
    // K3 wraps to M8 and K4 learns into that slot on the same scan.
    let saved = k.voice_edit(0, 0, [0, 0, -1, 1]);
    assert_eq!(saved.slot, 7);
    assert_eq!(saved.feedback, MemoryFeedback::Learned);
    let chord = saved.stored.expect("learned");
    assert_eq!(chord.intervals(), [Some(0), Some(3), Some(7), Some(10)]);
    assert_eq!(k.tracks[0], before);
    assert_eq!(k.keys.chord(Channel::One), &arp);
    assert_eq!(k.voice_edit(0, 0, [0; 4]), saved);

    // A fifth pitch is still physically held even when a voice was stolen.
    k.press(note(72, 90));
    let failed = k.voice_edit(0, 0, LEARN);
    assert_eq!(failed.feedback, MemoryFeedback::Invalid);
    assert_eq!(failed.stored, Some(chord));
    k.keys.clear(Channel::One);
    assert_eq!(k.voice_edit(0, 0, LEARN), failed);
    assert_eq!(
        k.voice_edit(0, 0, [0, 0, 1, -1]).feedback,
        MemoryFeedback::Empty
    );
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Poly);
    assert_eq!(
        k.voice_edit(0, 0, [0, 0, -1, -1]).feedback,
        MemoryFeedback::Recalled
    );
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Chord(chord));
}

#[test]
fn recall_transposes_on_any_strip_and_browsing_never_revoices_it() -> Result<(), Error> {
    let mut k = Keyboard::<4>::new();
    k.tracks[0].reassign(Channel::One, Assignment::new(Part::Hoover));
    for pitch in [60, 63, 67] {
        k.press(note(pitch, 100));
    }
    let saved = k.voice_edit(0, 0, LEARN).stored.expect("minor triad");
    k.nav.focus = Channel::Two;
    for part in [Part::Hoover, Part::Supersaw, Part::Fm, Part::Wavetable] {
        k.tracks[1].reassign(Channel::Two, Assignment::new(part));
        k.press(note(62, 89));
        let before = k.tracks[1];
        k.voice_edit(0, 0, RECALL);
        let mode = VoiceMode::Chord(saved);
        let msg = match part {
            Part::Fm => at(FmMessage::VoiceMode(mode)),
            Part::Hoover => at(HooverMessage::VoiceMode(mode)),
            Part::Supersaw => at(SawMessage::VoiceMode(mode)),
            _ => at(WaveMessage::VoiceMode(mode)),
        };
        assert_eq!(k.tracks[1].events(Some(&before))?.as_slice(), &[msg]);
        let recalled = k.tracks[1];
        k.voice_edit(0, 0, [0, 0, 1, 0]);
        assert_eq!(k.tracks[1], recalled);
        k.voice_edit(0, 0, [0, 1, -1, 0]);
        let inverted = VoiceMode::Chord(saved.invert(1));
        assert_eq!(k.tracks[1].polyphony.mode, inverted);
        k.voice_edit(0, 1, [-1, 0, 0, 0]);
        assert_eq!(k.tracks[1].polyphony.mode, inverted);
        assert_eq!(k.voice_edit(0, 0, RECALL).stored, Some(saved));
        assert_eq!(k.tracks[1], recalled);
        k.release(62);
    }

    // Overwriting the shared slot leaves its other users playing their copies.
    k.nav.focus = Channel::One;
    k.press(note(70, 100));
    assert_ne!(k.voice_edit(0, 0, LEARN).stored, Some(saved));
    assert_eq!(k.tracks[1].polyphony.mode, VoiceMode::Chord(saved));
    Ok(())
}

#[test]
fn inversion_and_spread_survive_mode_changes_and_two_handed_edits() {
    let mut k = Keyboard::<1>::new();
    k.tracks[0].reassign(Channel::One, Assignment::new(Part::Supersaw));
    k.voice_edit(1, 1, [0, 1, 0, 0]);
    let minor = VoiceMode::Chord(Chord::MAJOR.turn(1).invert(1));
    assert_eq!(k.tracks[0].polyphony.mode, minor);
    k.voice_edit(1, 0, [0; 4]);
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Unison);
    k.voice_edit(0, 60, [-5, 0, 0, 0]);
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Spread(100));
    k.voice_edit(0, 9, [-9, 0, 0, 0]);
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Spread(100));
    k.voice_edit(-1, 0, [0; 4]);
    assert_eq!(k.tracks[0].polyphony.mode, minor);
    k.voice_edit(1, 0, [0; 4]);
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Spread(100));
    k.voice_edit(0, -50, [0; 4]);
    assert_eq!(k.tracks[0].polyphony.mode, VoiceMode::Unison);
    k.tracks[0].reassign(Channel::One, Assignment::new(Part::Guitar));
    let initial = k.tracks[0];
    assert_eq!(k.voice_edit(0, 12, [3, 2, 1, 1]), MemoryView::default());
    assert_eq!(k.tracks[0], initial);
}

#[test]
fn learned_chords_match_factory_audio_and_spread_changes_keep_the_attack() -> Result<(), Error> {
    for part in [Part::Fm, Part::Hoover, Part::Supersaw, Part::Wavetable] {
        with_instrument(44_118, |rack| {
            let mut tracks = [Track::new(Assignment::new(part)); CHANNELS];
            let mut buses = [[I24::default(); 128]; BUS_COUNT];
            let learned = Chord::learn([70, 67, 60, 63]).expect("minor seventh");
            let mut keys = Keys::<1>::new();
            let modes = [
                VoiceMode::Chord(Chord::MINOR_SEVENTH),
                VoiceMode::Chord(learned),
                VoiceMode::Unison,
                VoiceMode::Unison,
            ];
            for (channel, mode) in Channel::ALL.into_iter().zip(modes) {
                let track = &mut tracks[channel.index()];
                track.polyphony.mode = mode;
                keys.midi(channel, MidiAction::On(note(65, 96)), track);
                keys.snapshot(channel, track);
            }

            // The two left strips play the same intervals from different
            // sources. The right pair provides a continuous unison reference.
            let [factory, user, reference, edited] = Channel::ALL.map(Channel::source_bus);
            for _ in 0..6 {
                rack.render(tracks, &mut buses)?;
                assert_eq!(buses[factory], buses[user], "{part:?}");
                assert_eq!(buses[reference], buses[edited], "{part:?}");
            }
            assert!(buses[factory].iter().any(|s| s.inner() != 0));
            assert!(buses[reference].iter().any(|s| s.inner() != 0));

            // Changing the representation at the default width must be
            // sample-identical even halfway through Hoover's pitch sweep.
            tracks[3].polyphony.mode = VoiceMode::Spread(50);
            rack.render(tracks, &mut buses)?;
            assert_eq!(buses[reference], buses[edited], "{part:?}");
            tracks[3].polyphony.mode = VoiceMode::Spread(100);
            rack.render(tracks, &mut buses)?;
            assert_ne!(buses[reference], buses[edited], "{part:?}");
            Ok(())
        })?;
    }
    Ok(())
}
