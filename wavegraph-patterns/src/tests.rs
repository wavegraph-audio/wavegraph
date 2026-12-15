use super::*;

#[test]
fn clip_event_packs_the_tick_without_touching_the_midi_kind() {
    use wavegraph_core::midi::Note;
    for message in [
        MidiMessage::On(Note {
            number: 69,
            velocity: 98,
        }),
        MidiMessage::Off(69),
        MidiMessage::Control(1, 127),
    ] {
        for tick in [0, 15, 16, 512, 4095] {
            let event = Event::new(tick, message).expect("valid clip event");
            assert_eq!((event.tick(), event.message()), (tick, message));
        }
        assert!(Event::new(4096, message).is_none());
    }
    assert!(Event::new(0, MidiMessage::Off(128)).is_none());
}

#[test]
fn directory_contains_exactly_the_selected_slots() {
    assert_eq!(word(&IMAGE[4..]), Some(IMAGE.len()));
    let slots = Bank::ALL.len().saturating_mul(SLOTS);
    assert_eq!(word(&IMAGE[6..]), (slots > 0).then_some(6 + 2 * slots));
    assert!(Clip::read(IMAGE, slots).is_none());
    for &(bank, _) in Bank::ALL {
        for slot in 0..SLOTS {
            assert!(bank.clip(slot).is_some());
        }
        assert!(bank.clip(SLOTS).is_none());
    }
}

#[cfg(any(feature = "all-banks", feature = "bank-sync"))]
#[test]
fn selected_clips_match_their_full_factory_directory_entries() {
    for &(bank, name) in Bank::ALL {
        let index = FACTORY_BANKS
            .iter()
            .position(|&source| source == name)
            .expect("factory bank");
        for slot in 0..SLOTS {
            let full = Clip::read(factory::IMAGE, index * SLOTS + slot).expect("factory slot");
            assert_eq!(bank.clip(slot), Some(full), "{name} slot {slot}");
        }
    }
}

#[test]
fn read_validates_record_boundaries_and_ignores_the_saved_tail() {
    let mut image = *b"WGS1\x15\0\x08\0\x01\x01\x02\x00\x3c\x09\x00\x3c\x70\x08\x08\x3c\x40tail";
    let clip = Clip::read(&image, 0).expect("one bar");
    assert_eq!(clip.pitches, &[60]);
    assert_eq!(clip.events[1].tick(), TICKS_PER_BAR);
    assert_eq!(clip.events[1].message(), MidiMessage::Off(60));
    assert!(Clip::read(&image, 1).is_none());
    assert!(Clip::read(&image[..20], 0).is_none());

    image[17] = 0x18; // Tick 129, beyond the loop boundary.
    assert!(Clip::read(&image, 0).is_none());
    image[17] = 0x0c; // Unsupported MIDI status.
    assert!(Clip::read(&image, 0).is_none());
    image[17] = 0x08;
    image[4] = 22; // First saved byte would spill into the event records.
    assert!(Clip::read(&image, 0).is_none());
}

#[test]
fn saved_slot_and_bar_ids_are_sorted_unique_and_keep_older_edits() {
    let mut last = 0;
    for slot in 0..16 {
        for bar in 0..4 {
            let key = bank::bar_key(slot, bar).expect("valid slot and bar");
            assert!(key > last);
            if slot < 8 {
                assert_eq!(key, (slot + 1) << 4 | bar);
            }
            assert_eq!(bank::slot_bar(key), Some((slot, bar)));
            last = key;
        }
    }
    for key in 0..=255 {
        if let Some((slot, bar)) = bank::slot_bar(key) {
            assert_eq!(bank::bar_key(slot, bar), Some(key));
        }
    }
    assert_eq!(bank::slot_bar(0), None);
    assert_eq!(bank::bar_key(16, 0), None);
    assert_eq!(bank::bar_key(0, 4), None);
}

#[test]
fn restoring_one_voice_in_a_packed_kit_keeps_other_hits_and_explicit_rests() {
    use wavegraph_sequencer::drum::DrumEdit;
    let pads = Some([36, 38, 39, 42, 46, 51]);
    let mut step = bank::Step::from_packed(u16::from_le_bytes([0b1010, 91]), pads);
    let hat = step.drum_edit(3);
    step.set_drum_edit(1, DrumEdit::Inherit);
    let mut bytes = [0; bank::MAX_BAR_BYTES];
    let len = bank::write_bar(
        0x3310,
        pads,
        |i| if i == 0 { step } else { bank::Step::EMPTY },
        &mut bytes,
    )
    .expect("sparse drum bar");
    let mut decoded = [bank::Step::EMPTY];
    bank::read_bar_steps(|i| bytes[..len].get(i).copied(), pads, 0, &mut decoded)
        .expect("round trip");
    assert_eq!(decoded[0], step);
    assert_eq!(step.drum_edit(1), DrumEdit::Inherit);
    assert_eq!(step.drum_edit(3), hat);
    for lane in [0, 2, 4, 5] {
        assert_eq!(step.drum_edit(lane), DrumEdit::Erase);
    }
}

#[cfg(feature = "song")]
#[test]
fn legacy_and_sixteen_slot_songs_round_trip_with_takes_and_following_edits() {
    // Captured S1 payload from the eight-slot firmware plus one untouched edit.
    let legacy = *b"\0\0S1\x0d\0\x00\xf0\x49\xf2\xc5\xd1\xdb\xf6\x21\x84\x03\xf1\xf3\x10\x02";
    let (mut song, steps) = bank::read_song(&legacy).expect("legacy song");
    assert_eq!(steps, &[0x10, 2]);
    assert_eq!(song.scenes[2].slots(), [5, 0, 7, 0]);
    assert_eq!(song.scenes[2].enabled(), [true, false, true, true]);
    assert_eq!(song.take.launch(0), Some(1));
    assert_eq!(song.take.launch(2), Some(3));
    let mut bytes = [0; bank::MAX_SONG_LEN + 2];
    let len = bank::write_song(&song, &mut bytes).expect("encode legacy song");
    assert_eq!(&bytes[..len], &legacy[..legacy.len() - 2]);

    let high = bank::Scene::new([15, 8, 14, 0], [false, true, false, true]).expect("valid scene");
    song.scenes[3] = high;
    song.take.initial = high;
    song.take.bars = 32;
    song.take.set_launch(31, Some(2));
    let len = bank::write_song(&song, &mut bytes).expect("encode extended song");
    assert_eq!(len, bank::MAX_SONG_LEN);
    assert_eq!(&bytes[..4], b"\0\0S2");
    bytes[len..].copy_from_slice(steps);
    assert_eq!(bank::read_song(&bytes), Some((song, steps)));
    assert!(bank::write_song(&song, &mut bytes[..len - 1]).is_none());
    assert!(bank::read_song(&bytes[..len - 1]).is_none());
    bytes[8] = 0x10; // Only four enable bits exist.
    assert!(bank::read_song(&bytes).is_none());

    let mut invalid = legacy;
    invalid[18] = 0x03; // Launch past bar three.
    assert!(bank::read_song(&invalid).is_none());
    invalid[18] = 0xf4; // No fifth scene.
    assert!(bank::read_song(&invalid).is_none());
    invalid[18] = legacy[18];
    invalid[16] = 33;
    assert!(bank::read_song(&invalid).is_none());
}
