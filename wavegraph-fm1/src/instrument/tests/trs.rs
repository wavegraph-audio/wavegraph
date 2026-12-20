//! Exercise the live inputs together, including the USB session boundary.

use super::*;
use fm1::trs_midi::midly::stream::MidiStream;
use wavegraph_arp::{Clock, Config};

fn trs(keyboard: &mut Keyboard<2>, bytes: &[u8]) {
    MidiStream::new().feed(bytes, |event| {
        keyboard.keys.trs(&mut keyboard.tracks, event)
    });
    keyboard.snapshot();
}

fn disconnect_usb(keyboard: &mut Keyboard<2>) {
    keyboard
        .keys
        .drain_midi(&mut keyboard.tracks, core::iter::empty(), || 1);
    keyboard.snapshot();
}

#[test]
fn one_pitch_has_three_independent_owners() {
    let mut k = Keyboard::<2>::new();
    k.press(note(60, 70));
    trs(&mut k, &[0x90, 60, 80]);
    k.keys
        .midi(Channel::One, MidiAction::On(note(60, 90)), &mut k.tracks[0]);
    k.snapshot();
    assert_eq!(k.gates()[0].note, Some(note(60, 90)));
    disconnect_usb(&mut k);
    assert_eq!(k.gates()[0].note, Some(note(60, 80)));
    trs(&mut k, &[0x90, 60, 0]);
    assert_eq!(k.gates()[0].note, Some(note(60, 70)));
    k.release(60);
    assert!(k.keys.chord(Channel::One).is_empty());
}

#[test]
fn simultaneous_full_ranges_and_a_trs_overrun_preserve_usb_strikes() {
    let mut k = Keyboard::<2>::new();
    for n in 0..=127 {
        k.keys
            .midi(Channel::One, MidiAction::On(note(n, 84)), &mut k.tracks[0]);
        trs(&mut k, &[0x90, n, 117]);
    }
    assert_eq!(k.gates()[0].note, Some(note(127, 117)));
    k.keys.reset_trs(&mut k.tracks);
    for n in (0..=127).rev() {
        k.snapshot();
        assert_eq!(k.gates()[0].note, Some(note(n, 84)));
        k.keys
            .midi(Channel::One, MidiAction::Off(n), &mut k.tracks[0]);
    }
    assert!(k.keys.chord(Channel::One).is_empty());
}

#[test]
fn running_status_clock_and_channel_mode_are_scoped_to_the_input() {
    let mut k = Keyboard::<2>::new();
    k.keys
        .midi(Channel::One, MidiAction::On(note(45, 91)), &mut k.tracks[0]);
    trs(
        &mut k,
        &[
            0x90, 60, 80, 62, 0xf8, 90, 62, 0, 0x91, 64, 88, 0x94, 72, 127,
        ],
    );
    assert_eq!(k.gates()[0].note, Some(note(60, 80)));
    assert_eq!(k.gates()[1].note, Some(note(64, 88)));
    trs(&mut k, &[0xb0, 123, 0]);
    assert_eq!(k.gates()[0].note, Some(note(45, 91)));
    assert_eq!(k.gates()[1].note, Some(note(64, 88)));
    trs(&mut k, &[0xff]);
    assert_eq!(k.gates()[0].note, Some(note(45, 91)));
    assert!(k.gates()[1].note.is_none());
}

#[test]
fn a_mixed_latched_chord_survives_source_resets_in_either_order() {
    for usb_first in [true, false] {
        let mut k = Keyboard::<2>::new();
        k.keys.set_latch(Channel::One, true);
        k.press(note(60, 71));
        trs(&mut k, &[0x90, 64, 88, 0x80, 64, 0]);
        for action in [MidiAction::On(note(67, 94)), MidiAction::Off(67)] {
            k.keys.midi(Channel::One, action, &mut k.tracks[0]);
        }
        k.release(60);
        if usb_first {
            disconnect_usb(&mut k);
        } else {
            k.keys.reset_trs(&mut k.tracks);
        }
        let survivor = if usb_first {
            note(64, 88)
        } else {
            note(67, 94)
        };
        // Three sixteenths at 120 BPM and 1 kHz should wrap to the panel note.
        let mut expected = [note(60, 71), survivor, note(60, 71)].into_iter();
        let mut clock = Clock::new(1000, 1).expect("test clock");
        clock
            .render(
                k.keys.chord(Channel::One),
                Config::INITIAL,
                120,
                375,
                |event| {
                    if let MidiAction::On(strike) = event.message {
                        assert_eq!(Some(strike), expected.next());
                    }
                    Ok::<_, ()>(())
                },
            )
            .expect("infallible sink");
        assert_eq!(expected.next(), None);
        k.keys.set_latch(Channel::One, false);
        assert!(k.keys.chord(Channel::One).is_empty());
    }
}

#[test]
fn a_released_double_does_not_keep_the_pitch_latched_after_a_reset() {
    let mut k = Keyboard::<2>::new();
    k.keys.set_latch(Channel::One, true);
    trs(&mut k, &[0x90, 60, 77]);
    for action in [MidiAction::On(note(60, 90)), MidiAction::Off(60)] {
        k.keys.midi(Channel::One, action, &mut k.tracks[0]);
    }
    disconnect_usb(&mut k);
    assert!(!k.keys.chord(Channel::One).is_empty());
    k.keys.reset_trs(&mut k.tracks);
    assert!(k.keys.chord(Channel::One).is_empty());
}

#[test]
fn only_the_last_writer_can_reset_a_gesture() {
    let mut k = Keyboard::<2>::new();
    k.tracks[0] = Track::new(Assignment::new(Part::Guitar));
    let slide = crate::bass::CC_SLIDE;
    trs(&mut k, &[0xe0, 127, 127, 0xb2, slide, 127, 74, 93]);
    disconnect_usb(&mut k);
    assert_eq!(k.tracks[0].guitar().1, GuitarWheel::Pitch(8191));
    assert!(k.tracks[2].bass.slide);
    k.keys
        .midi(Channel::One, MidiAction::Control(1, 32), &mut k.tracks[0]);
    k.keys.reset_trs(&mut k.tracks);
    assert_eq!(k.tracks[0].guitar().1, GuitarWheel::Mod(32));
    assert!(!k.tracks[2].bass.slide);
    assert_eq!(k.tracks[2].bass.midi_value(74, k.tracks[2].voice), Some(93));
}
