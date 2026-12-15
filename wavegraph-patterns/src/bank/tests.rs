use super::*;

fn visited(bytes: &[u8]) -> (Option<()>, usize) {
    let mut count = 0;
    let result = visit_bars(bytes, |_, _| count += 1);
    (result, count)
}

fn round_trip(id: u16, pads: Option<[u8; 6]>, steps: [Step; 16], bytes: &mut [u8]) -> usize {
    let len = write_bar(id, pads, |i| steps[usize::from(i)], bytes).expect("bar fits");
    let record = &bytes[..len];
    let mut count = 0;
    assert_eq!(
        visit_bars(record, |key, raw| {
            assert_eq!(key, id);
            assert_eq!(raw, record);
            count += 1;
        }),
        Some(())
    );
    assert_eq!(count, 1);
    for end in 1..len {
        assert_eq!(visited(&record[..end]), (None, 0));
    }
    let read = |i: usize| record.get(i).copied();
    let mut whole = [Step::EMPTY; 16];
    assert_eq!(read_bar_steps(read, pads, 0, &mut whole), Some(()));
    assert_eq!(whole, steps);
    for (i, expected) in (0..16).zip(steps) {
        let mut step = Step::EMPTY;
        assert_eq!(
            read_bar_steps(read, pads, i, core::slice::from_mut(&mut step)),
            Some(())
        );
        assert_eq!(step, expected);
    }
    len
}

#[test]
fn packed_bars_preserve_native_articulation_and_kit_lanes() {
    let pads = Kit::Tr808.lanes([36, 38, 42, 46, 39, 56]);
    let mut bytes = [0; 34];
    for (id, kit, words) in [
        (0x02f7, None, [0x64ad, 0xe42f, 0]),
        (0x2410, Some(pads), [0x4918, 0x6724, 0]),
    ] {
        let steps = core::array::from_fn(|i| Step::from_packed(words[i % 3], kit));
        assert_eq!(round_trip(id, kit, steps, &mut bytes), 34);
        assert_eq!(&bytes[..2], &(id | PACKED).to_le_bytes());
        for (i, word) in bytes[2..].as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(word, &words[i % 3].to_le_bytes());
        }
    }
}

#[test]
fn sparse_bars_preserve_mixed_velocities_rests_and_extra_notes() {
    let pads = [36, 38, 39, 42, 46, 51];
    let hit = Step {
        mask: EDITED | VOICES,
        notes: core::array::from_fn(|i| {
            u16::from_le_bytes([pads[i], if i == 0 { 80 } else { 90 }])
        }),
    };
    let mut bytes = [0; MAX_BAR_BYTES];
    assert_eq!(
        round_trip(0x3310, Some(pads), [hit; 16], &mut bytes),
        MAX_BAR_BYTES
    );
    assert!(write_bar(0x3310, Some(pads), |_| hit, &mut bytes[..MAX_BAR_BYTES - 1]).is_none());

    let mut sparse = [Step::EMPTY; 16];
    sparse[4] = Step {
        mask: EDITED | 0x22,
        ..Step::EMPTY
    };
    sparse[15] = hit;
    let len = round_trip(0x3310, Some(pads), sparse, &mut bytes);
    assert!(len < MAX_BAR_BYTES);
    assert_eq!(&bytes[..6], &[0x10, 0x33, 0x10, 0x80, 0xa2, 0]);
    let chord = Step {
        mask: EDITED | GENERATED | 3,
        notes: [0x6480 | 45, 0x5540, 0, 0, 0, 0],
    };
    round_trip(0x0110, None, [chord; 16], &mut bytes);
    assert_eq!(bytes[1], 1);
}

#[test]
fn indexed_playback_skips_preceding_note_payloads() {
    let mut packed = [0; 34];
    packed[..2].copy_from_slice(&[0x10, 0x82]);
    packed[32..].copy_from_slice(&[45, 100]);
    let sparse = [0x10, 2, 1, 0x80, 0x81, 43, 90, 0x81, 45, 100];
    for (record, skipped) in [(&packed[..], 2..32), (&sparse[..], 5..7)] {
        assert_eq!(visited(record), (Some(()), 1));
        let read = |i| {
            assert!(!skipped.contains(&i));
            record.get(i).copied()
        };
        let mut step = Step::EMPTY;
        assert_eq!(
            read_bar_steps(read, None, 15, core::slice::from_mut(&mut step)),
            Some(())
        );
        assert_eq!(step.notes[0], u16::from_le_bytes([45, 100]));
    }
}

#[test]
fn empty_ordered_and_invalid_records() {
    assert_eq!(write_bar(0x0210, None, |_| Step::EMPTY, &mut []), Some(0));
    assert_eq!(visited(&[]), (Some(()), 0));
    let bar = [0x20, 2, 1, 0, EDITED];
    let mut pair = [0; 10];
    pair[..5].copy_from_slice(&bar);
    pair[5..].copy_from_slice(&bar);
    for (next, expected) in [
        (0x10, (None, 1)), // earlier record
        (0x20, (None, 1)), // duplicate record
        (0x24, (None, 1)), // invalid bar index
        (0x30, (Some(()), 2)),
    ] {
        pair[5] = next;
        assert_eq!(visited(&pair), expected);
    }
    for bad in [
        &[0x10, 0x40, 1, 0, EDITED][..],      // unknown channel
        &[0x10, 0x0d, 1, 0, EDITED],          // unknown bank
        &[0x10, 2, 0, 0],                     // zero sparse step mask
        &[0x10, 2, 1, 0, 1, 45, 100],         // missing edit flag
        &[0x10, 4, 1, 0, 0xa0, 0x10, 56, 80], // stored lane outside the replacement mask
    ] {
        assert_eq!(visited(bad), (None, 0));
    }
}
