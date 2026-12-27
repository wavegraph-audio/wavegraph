//! Save the sequencer on the control flow. WGQ4 stores little-endian BPM,
//! shuffle, four instrument tags, and twenty selected slots. Patterns and
//! slots are in strip order, then bank order (303, 808, 909, Mono, Poly).
//! WGQ3 omits Poly and WGQ2 omits both synths. Keep writing the oldest
//! tagged format that can represent the rack. WGQ1 has no tags and only
//! one bank per strip in factory order.
//! Each pattern starts with the loop length in sixteenths
//! (one byte, zero for full length) and a 64-bit mask of edited steps.
//! Each set bit, lowest first, contributes one six-byte instrument edit.
//! The trailing Adler-32 covers everything including the version tag.
//!
//! Factory events stay in the firmware. Changing the bank order, the meaning
//! of an inherited step, or the cell encoding requires a new format version.

use crate::{
    controls::Controls,
    edit::{Edit, Phrase},
    instrument::Instrument,
};
use wavegraph_patterns::{Bank, SLOTS};
use wavegraph_sequencer::Shuffle;

const WGQ1: &[u8; 4] = b"WGQ1";
const WGQ2: &[u8; 4] = b"WGQ2";
const WGQ3: &[u8; 4] = b"WGQ3";
const WGQ4: &[u8; 4] = b"WGQ4";
// Storage order is independent of the instrument picker.
const BANKS: [Instrument; Instrument::ALL.len()] = [
    Instrument::Tb303,
    Instrument::Tr808,
    Instrument::Tr909,
    Instrument::Mono,
    Instrument::Poly,
];
const WGQ2_BANKS: usize = 3;
const WGQ3_BANKS: usize = 4;
const CHANNELS: usize = Bank::ACID_RACK.len();
const LEGACY_MIN: usize = WGQ1.len() + 3 + CHANNELS + CHANNELS * SLOTS * 9 + 4;
// Each pattern needs a length and an eight-byte mask, plus at most 64 edits.
const HEADER: usize = WGQ4.len() + 3 + CHANNELS + CHANNELS * BANKS.len();
const MAX_BYTES: usize = HEADER + CHANNELS * BANKS.len() * SLOTS * (9 + 64 * 6) + 4;
type Buffer = heapless::Vec<u8, MAX_BYTES>;

/// RFC 1950, section 2.2. The running sum detects changed bytes and its
/// accumulated sum also depends on their order. Reducing each sum modulo
/// 65521, the largest prime below 2^16, keeps both in 16 bits.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Each addition combines at most two 16-bit values in u32."
)]
fn checksum(data: &[u8]) -> [u8; 4] {
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    ((b << 16) | a).to_le_bytes()
}

fn encode(controls: &Controls, out: &mut Buffer) -> Option<()> {
    let (magic, banks) = if !controls.patterns.can_omit_bank(Instrument::Poly) {
        (WGQ4, BANKS.as_slice())
    } else if !controls.patterns.can_omit_bank(Instrument::Mono) {
        (WGQ3, &BANKS[..WGQ3_BANKS])
    } else {
        (WGQ2, &BANKS[..WGQ2_BANKS])
    };
    out.clear();
    out.extend_from_slice(magic).ok()?;
    out.extend_from_slice(&controls.settings.transport.bpm.to_le_bytes())
        .ok()?;
    out.push(controls.patterns.shuffle.amount()).ok()?;
    for ch in 0..CHANNELS {
        out.push(controls.instrument(ch).tag()).ok()?;
    }
    for ch in 0..CHANNELS {
        for &engine in banks {
            out.push(controls.patterns.bank_slot(ch, engine)).ok()?;
        }
    }
    for ch in 0..CHANNELS {
        for &engine in banks {
            for slot in 0..SLOTS {
                let phrase = controls
                    .patterns
                    .bank_phrase(ch, engine, u8::try_from(slot).ok()?);
                encode_phrase(out, phrase)?;
            }
        }
    }
    let sum = checksum(out);
    out.extend_from_slice(&sum).ok()
}

fn encode_phrase(out: &mut Buffer, phrase: &Phrase) -> Option<()> {
    out.push(phrase.steps).ok()?;
    let pattern = &phrase.cells;
    let mut mask = 0_u64;
    for (i, &edit) in pattern.iter().enumerate() {
        if edit != Edit::INHERIT {
            mask |= 1 << i;
        }
    }
    out.extend_from_slice(&mask.to_le_bytes()).ok()?;
    for &edit in pattern {
        if edit != Edit::INHERIT {
            out.extend_from_slice(&edit.bytes()).ok()?;
        }
    }
    Some(())
}

fn patterns(
    mut data: &[u8],
    banks: Option<&[Instrument]>,
    mut visit: impl FnMut(usize, Instrument, u8, u8, Phrase),
) -> Option<()> {
    // WGQ1 stores only the default instrument's slot and bank for each strip.
    let count = CHANNELS.checked_mul(banks.map_or(1, <[Instrument]>::len))?;
    let (mut slots, rest) = data.split_at_checked(count)?;
    data = rest;
    for (ch, default) in Instrument::DEFAULTS.into_iter().enumerate() {
        for &engine in banks.unwrap_or(core::slice::from_ref(&default)) {
            let (&selected, rest) = slots.split_first()?;
            slots = rest;
            if usize::from(selected) >= SLOTS {
                return None;
            }
            let model = engine.model(ch);
            for slot in 0..SLOTS {
                let (&steps, rest) = data.split_first()?;
                if steps != 0 && steps >= Bank::ACID_RACK[model].clip(slot)?.bars.checked_mul(16)? {
                    return None;
                }
                data = rest;
                let (mask, rest) = data.split_first_chunk()?;
                let mask = u64::from_le_bytes(*mask);
                data = rest;
                let mut pattern = [Edit::INHERIT; 64];
                for (i, edit) in pattern.iter_mut().enumerate() {
                    if mask & (1 << i) != 0 {
                        let (bytes, rest) = data.split_first_chunk()?;
                        *edit = Edit::decode(model, *bytes).filter(|e| *e != Edit::INHERIT)?;
                        data = rest;
                    }
                }
                visit(
                    ch,
                    engine,
                    selected,
                    u8::try_from(slot).ok()?,
                    Phrase {
                        cells: pattern,
                        steps,
                    },
                );
            }
        }
    }
    data.is_empty().then_some(())
}

fn restore(controls: &mut Controls, file: &[u8]) -> Option<()> {
    if !(LEGACY_MIN..=MAX_BYTES).contains(&file.len()) {
        return None;
    }
    let (data, sum) = file.split_last_chunk()?;
    if checksum(data) != *sum {
        return None;
    }
    let (magic, data) = data.split_first_chunk()?;
    let banks = match magic {
        WGQ1 => None,
        WGQ2 => Some(&BANKS[..WGQ2_BANKS]),
        WGQ3 => Some(&BANKS[..WGQ3_BANKS]),
        WGQ4 => Some(BANKS.as_slice()),
        _ => return None,
    };
    let (tempo, data) = data.split_first_chunk()?;
    let bpm = u16::from_le_bytes(*tempo);
    let (&amount, data) = data.split_first()?;
    let shuffle = Shuffle::new(amount)?;
    if !(30..=300).contains(&bpm) {
        return None;
    }
    let mut data = data;
    let mut instruments = Instrument::DEFAULTS;
    if let Some(banks) = banks {
        for engine in &mut instruments {
            let (&tag, rest) = data.split_first()?;
            *engine = Instrument::from_tag(tag).filter(|i| banks.contains(i))?;
            data = rest;
        }
    }

    // Validate the complete immutable payload before changing even the first
    // pattern. Replaying that parse needs only one pattern of working space
    // instead of a second set of banks on the Wasm stack.
    patterns(data, banks, |_, _, _, _, _| {})?;
    for (ch, engine) in instruments.into_iter().enumerate() {
        controls.assign(ch, engine);
    }
    controls.patterns.clear_inactive();
    patterns(data, banks, |ch, engine, selected, slot, phrase| {
        controls
            .patterns
            .restore_phrase(ch, engine, selected, slot, phrase);
    })?;
    controls.settings.transport.bpm = bpm;
    controls.patterns.shuffle = shuffle;
    Some(())
}

#[cfg(target_arch = "wasm32")]
pub(crate) use storage::{load, save};

#[cfg(target_arch = "wasm32")]
mod storage {
    use super::*;
    use core::ffi::{CStr, c_char};

    const NAME: &CStr = c"sequencer.bin";

    unsafe extern "C" {
        fn vibe_store_size(name: *const c_char) -> i32;
        fn vibe_store_read(name: *const c_char, data: *mut u8, max_bytes: i32) -> i32;
        fn vibe_store_write(name: *const c_char, data: *const u8, bytes: i32) -> i32;
    }

    /// Called during initialization. A missing save is the normal first boot.
    #[inline(never)]
    pub(crate) fn load(controls: &mut Controls) -> Option<bool> {
        // SAFETY: the name is a static, nul-terminated string.
        let size = unsafe { vibe_store_size(NAME.as_ptr()) };
        if size == -1 {
            return None;
        }
        let mut buffer = [0; MAX_BYTES];
        let Some(file) = usize::try_from(size)
            .ok()
            .filter(|&n| n >= LEGACY_MIN)
            .and_then(|n| buffer.get_mut(..n))
        else {
            return Some(false);
        };
        // SAFETY: SDK storage is synchronous. The exclusive output slice has
        // exactly the checked capacity passed to the SDK.
        let read = unsafe { vibe_store_read(NAME.as_ptr(), file.as_mut_ptr(), size) };
        Some(read == size && restore(controls, file).is_some())
    }

    #[inline(never)]
    pub(crate) fn save(controls: &Controls) -> bool {
        let mut buffer = Buffer::new();
        if encode(controls, &mut buffer).is_none() {
            return false;
        }
        let Ok(size) = i32::try_from(buffer.len()) else {
            return false;
        };
        // SAFETY: the static name and all initialized bytes stay live for the
        // complete synchronous write. The SDK retains neither pointer.
        unsafe { vibe_store_write(NAME.as_ptr(), buffer.as_ptr(), size) == 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::BassEdit;
    use wavegraph_core::midi::Note;

    const WGQ2_HEADER: usize = WGQ2.len() + 3 + CHANNELS + CHANNELS * WGQ2_BANKS;
    const WGQ2_MIN: usize = WGQ2_HEADER + CHANNELS * WGQ2_BANKS * SLOTS * 9 + 4;

    fn snapshot() -> Buffer {
        let mut c = Controls::new();
        c.settings.transport.bpm = 300;
        c.settings.transport.toggle();
        for (ch, slot) in [0, 1, 14, 15].into_iter().enumerate() {
            c.patterns.select(ch, slot);
        }
        c.patterns.shuffle = Shuffle::new(100).expect("full shuffle");
        let mut bass = [Edit::INHERIT; 64];
        bass[0] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note: Note {
                number: 36,
                velocity: 127,
            },
            gate: 8,
            slide: true,
        });
        bass[63] = Edit::INHERIT.with_bass(BassEdit::Rest);
        c.patterns.score.replace(
            0,
            0,
            Phrase {
                cells: bass,
                steps: 15,
            },
        );
        let mut kit = [Edit::INHERIT; 64];
        kit[63] = Edit::INHERIT.with_drum(0, Some(0)).with_drum(5, Some(1));
        c.patterns.score.replace(
            3,
            15,
            Phrase {
                cells: kit,
                steps: 0,
            },
        );
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("bounded save");
        file
    }

    #[test]
    fn restores_sparse_edits_but_does_not_start_playback() {
        let file = snapshot();
        assert_eq!(file.len(), WGQ2_MIN + 3 * 6);
        assert_eq!(&file[..11], b"WGQ2\x2c\x01\x64\x00\x00\x01\x02");
        assert_eq!(
            &file[11..WGQ2_HEADER],
            &[0, 0, 0, 1, 0, 0, 0, 14, 0, 0, 0, 15]
        );
        assert_eq!(
            &file[WGQ2_HEADER..WGQ2_HEADER + 9],
            &[15, 1, 0, 0, 0, 0, 0, 0, 128]
        );
        let mut c = Controls::new();
        c.patterns.score.replace(
            1,
            5,
            Phrase {
                cells: [Edit::SILENT_BASS; 64],
                steps: 3,
            },
        );
        restore(&mut c, &file).expect("valid file");
        assert!(!c.settings.transport.playing());
        assert_eq!(c.settings.transport.bpm, 300);
        assert_eq!(c.patterns.shuffle.amount(), 100);
        assert_eq!(c.patterns.slots(), [0, 1, 14, 15]);
        assert_eq!(c.patterns.score.get(1, 5), &Phrase::FACTORY);
        assert_eq!(c.patterns.length(0), 15);
        assert!(c.patterns.score.get(0, 0).cells[0].blank());
        assert_eq!(c.patterns.score.get(3, 15).cells[63].drum(0), Some(0));
        assert_eq!(c.patterns.score.get(3, 15).cells[63].drum(5), Some(1));
        let mut copy = Buffer::new();
        encode(&c, &mut copy).expect("resave");
        assert_eq!(copy, file);
    }

    #[test]
    fn reads_original_project_with_factory_assignments_and_migrates_on_save() {
        let mut file = Buffer::new();
        file.extend_from_slice(b"WGQ1\x7a\x00\x13\x00\x01\x02\x03")
            .expect("header");
        file.extend_from_slice(&[15, 1, 0, 0, 0, 0, 0, 0, 0, 116, 45, 6, 1, 0, 255])
            .expect("note");
        file.extend_from_slice(&[0; (CHANNELS * SLOTS - 1) * 9])
            .expect("remaining patterns");
        let sum = checksum(&file);
        file.extend_from_slice(&sum).expect("checksum");
        let mut c = Controls::new();
        restore(&mut c, &file).expect("original project");
        assert_eq!(
            c.patterns.assignments().map(|a| a.instrument),
            Instrument::DEFAULTS
        );
        assert_eq!(c.patterns.slots(), [0, 1, 2, 3]);
        assert_eq!(c.patterns.shuffle.amount(), 19);
        assert_eq!(c.patterns.length(0), 15);
        assert_eq!(
            c.patterns.score.get(0, 0).cells[0].bass(),
            BassEdit::Play {
                note: Note {
                    number: 45,
                    velocity: 116
                },
                gate: 6,
                slide: true,
            }
        );
        encode(&c, &mut file).expect("new save");
        assert_eq!(&file[..4], b"WGQ2");
    }

    #[test]
    fn inactive_banks_keep_their_own_edits_and_selected_slots_after_restart() {
        use crate::{
            instrument::Instrument::{Tb303, Tr808, Tr909},
            sequence::page::Tool,
        };
        let mut c = Controls::new();
        c.patterns.select(0, 4);
        c.patterns.turn_length(0, -3);
        let bass = *c.patterns.score.get(0, 4);
        c.assign(0, Tr808);
        c.patterns.select(0, 3);
        c.patterns.tool(0, Tool::New);
        c.patterns.tool(0, Tool::New);
        let drums = *c.patterns.score.get(0, 3);
        assert_ne!(drums, Phrase::FACTORY);
        c.assign(0, Tr909);
        c.patterns.select(0, 2);
        c.patterns.turn_length(0, -1);
        c.assign(2, Tb303);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("all banks");
        let mut other = Controls::new();
        restore(&mut other, &file).expect("restore");
        assert_eq!(
            other.patterns.assignments().map(|a| a.instrument),
            [Tr909, Tb303, Tb303, Tr909]
        );
        assert_eq!(other.patterns.slot(0), 2);
        assert_eq!(other.patterns.length(0), c.patterns.length(0));
        other.assign(0, Tb303);
        assert_eq!(other.patterns.slot(0), 4);
        assert_eq!(other.patterns.score.get(0, 4), &bass);
        other.assign(0, Tr808);
        assert_eq!(other.patterns.slot(0), 3);
        assert_eq!(other.patterns.score.get(0, 3), &drums);
        other.assign(0, Tr909);
        let mut copy = Buffer::new();
        encode(&other, &mut copy).expect("resave");
        assert_eq!(file, copy);
    }

    #[test]
    fn migrate_a_rack_only_when_the_new_bank_has_state_to_remember() {
        use Instrument::{Mono, Tb303, Tr909};
        let mut c = Controls::new();
        let original = snapshot();
        restore(&mut c, &original).expect("WGQ2 rack");
        c.assign(1, Mono);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("assigned Monosynth");
        assert_eq!(&file[..4], WGQ3);
        assert_eq!(&file[7..11], &[0, 3, 1, 2]);
        let mut other = Controls::new();
        restore(&mut other, &file).expect("WGQ3 rack");
        assert_eq!(other.instrument(1), Mono);
        assert_eq!(other.patterns.slot(1), 0);
        assert_eq!(other.patterns.bank_slot(1, Tb303), 1);
        assert_eq!(other.patterns.score.get(0, 0), c.patterns.score.get(0, 0));
        assert_eq!(other.patterns.score.get(3, 15), c.patterns.score.get(3, 15));
        other.assign(1, Tb303);
        encode(&other, &mut file).expect("unused Monosynth");
        assert_eq!(file, original);

        // An unedited slot selection alone survives a return to the kit.
        c.assign(1, Tb303);
        c.assign(3, Mono);
        c.patterns.select(3, 15);
        c.assign(3, Tr909);
        encode(&c, &mut file).expect("parked selection");
        assert_eq!(&file[..4], WGQ3);
        restore(&mut other, &file).expect("selection");
        other.assign(3, Mono);
        assert_eq!(other.patterns.slot(3), 15);
    }

    #[test]
    fn wgq3_has_four_banks_and_upgrades_only_for_a_polysynth_assignment_or_edit() {
        use Instrument::{Mono, Poly, Tb303};
        // An unedited Monosynth project from the four-instrument rack.
        // The last slot byte selects the high Monosynth line on strip four.
        let mut prior = Buffer::new();
        prior
            .extend_from_slice(b"WGQ3\x7a\x00\x00\x00\x00\x01\x03")
            .expect("header");
        prior.extend_from_slice(&[0; 15]).expect("other slots");
        prior.push(7).expect("Monosynth slot");
        prior.extend_from_slice(&[0; 256 * 9]).expect("patterns");
        let sum = checksum(&prior);
        prior.extend_from_slice(&sum).expect("checksum");

        let mut c = Controls::new();
        restore(&mut c, &prior).expect("WGQ3");
        assert_eq!(c.instrument(3), Mono);
        assert_eq!(c.patterns.slot(3), 7);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("unchanged");
        assert_eq!(file, prior);

        c.assign(3, Poly);
        assert_eq!(c.patterns.slot(3), 0);
        encode(&c, &mut file).expect("Polysynth assigned");
        assert_eq!(&file[..11], b"WGQ4\x7a\x00\x00\x00\x00\x01\x04");
        assert_eq!(file.len(), 31 + 320 * 9 + 4);
        assert_eq!(&file[26..31], &[0, 0, 0, 7, 0]);
        let mut other = Controls::new();
        restore(&mut other, &file).expect("WGQ4");
        assert_eq!(other.instrument(3), Poly);
        other.assign(3, Mono);
        encode(&other, &mut file).expect("unused Polysynth");
        assert_eq!(file, prior);

        c.patterns.select(3, 15);
        c.assign(3, Mono);
        encode(&c, &mut file).expect("parked selection");
        assert_eq!(&file[..4], WGQ4);
        restore(&mut other, &file).expect("parked selection");
        assert_eq!(other.patterns.bank_slot(3, Poly), 15);
        assert_eq!(other.patterns.slot(3), 7);

        // Reject a Poly assignment in a WGQ3 file even with a valid checksum.
        let (payload, sum) = prior.split_last_chunk_mut::<4>().expect("checksum");
        payload[7] = Poly.tag();
        *sum = checksum(payload);
        assert_eq!(restore(&mut other, &prior), None);
        assert_eq!(other.instrument(0), Tb303);
        assert_eq!(other.patterns.bank_slot(3, Poly), 15);

        // Loading an older project over a used rack clears omitted banks.
        restore(&mut other, &snapshot()).expect("WGQ2");
        assert!(other.patterns.can_omit_bank(Poly));
        assert!(other.patterns.can_omit_bank(Mono));
    }

    #[test]
    fn validate_the_last_parked_synth_edit_before_switching_any_strip() {
        for (engine, magic) in [(Instrument::Mono, WGQ3), (Instrument::Poly, WGQ4)] {
            validate_parked_edit(engine, magic);
        }
    }

    fn validate_parked_edit(engine: Instrument, magic: &[u8; 4]) {
        let mut c = Controls::new();
        c.assign(3, engine);
        let mut phrase = Phrase::FACTORY;
        phrase.cells[63] = Edit::SILENT_BASS.with_bass(BassEdit::Play {
            note: Note {
                number: 61,
                velocity: 102,
            },
            gate: 4,
            slide: true,
        });
        c.patterns.score.replace(3, 15, phrase);
        c.assign(3, Instrument::Tr909);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("unselected edit");
        assert_eq!(&file[..4], magic);
        let mut other = Controls::new();
        restore(&mut other, &file).expect("parked synth");
        assert_eq!(other.patterns.bank_phrase(3, engine, 15), &phrase);
        assert_eq!(other.patterns.score.get(3, 15), &Phrase::FACTORY);

        // Corrupt the gate in the last six-byte cell and recompute the
        // checksum so the decoder has to reach that cell.
        let (payload, sum) = file.split_last_chunk_mut::<4>().expect("checksum");
        payload[7] = engine.tag();
        let (_, last) = payload.split_last_chunk_mut::<6>().expect("last edit");
        last[2] = 9;
        *sum = checksum(payload);
        assert_eq!(restore(&mut other, &file), None);
        assert_eq!(other.instrument(0), Instrument::Tb303);
        assert_eq!(other.patterns.bank_phrase(3, engine, 15), &phrase);
    }

    #[test]
    fn empty_and_dense_scores_reach_the_file_size_bounds() {
        let mut c = Controls::new();
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("empty score");
        assert_eq!(file.len(), WGQ2_MIN);
        restore(&mut c, &file).expect("minimum");
        for ch in 0..CHANNELS {
            for engine in BANKS {
                let silent = if engine.is_melodic() {
                    Edit::SILENT_BASS
                } else {
                    Edit::SILENT_KIT
                };
                for slot in 0..SLOTS {
                    c.patterns.restore_phrase(
                        ch,
                        engine,
                        0,
                        u8::try_from(slot).expect("slot"),
                        Phrase {
                            cells: [silent; 64],
                            steps: 1,
                        },
                    );
                }
            }
        }
        encode(&c, &mut file).expect("dense score");
        assert_eq!(file.len(), MAX_BYTES);
        let mut other = Controls::new();
        restore(&mut other, &file).expect("maximum");
        assert!(other.patterns.score.iter().eq(c.patterns.score.iter()));
        for ch in 0..CHANNELS {
            for engine in BANKS {
                for slot in 0..SLOTS {
                    let slot = u8::try_from(slot).expect("slot");
                    assert_eq!(
                        other.patterns.bank_phrase(ch, engine, slot),
                        c.patterns.bank_phrase(ch, engine, slot)
                    );
                }
            }
        }
    }

    #[test]
    fn invalid_files_never_apply_a_partial_pattern_or_transport() {
        let file = snapshot();
        let mut c = Controls::new();
        for end in 0..file.len() {
            assert_eq!(restore(&mut c, &file[..end]), None);
        }
        let mut bad = file.clone();
        bad[6] ^= 1;
        assert_eq!(restore(&mut c, &bad), None);

        // Recompute the checksum to reach semantic validation, in particular
        // the very last 909 edit after the earlier 303 edits have parsed.
        let (payload, _) = file.split_last_chunk::<4>().expect("checksum");
        for (index, value) in [
            (3, b'5'), // unknown format
            (3, b'4'), // mismatched format and bank count
            (3, b'3'), // mismatched format and bank count
            (4, 45),   // 301 BPM
            (6, 101),
            (10, 3),               // Monosynth is not a WGQ2 bank
            (10, 4),               // Polysynth is not a WGQ2 bank
            (WGQ2_HEADER - 1, 16), // invalid inactive or active slot
            (WGQ2_HEADER, 65),     // invalid loop
            (WGQ2_HEADER + 1, 3),  // missing edit
            (WGQ2_HEADER + 1, 0),  // trailing edit
            (payload.len().checked_sub(1).expect("last byte"), 128),
        ] {
            let mut changed = Buffer::from_slice(payload).expect("payload");
            changed[index] = value;
            let sum = checksum(&changed);
            changed.extend_from_slice(&sum).expect("checksum");
            assert_eq!(restore(&mut c, &changed), None);
        }
        assert_eq!(c.settings.transport.bpm, 122);
        assert_eq!(c.patterns.shuffle.amount(), 0);
        assert_eq!(c.patterns.slots(), [0; 4]);
        assert_eq!(c.patterns.score.get(0, 0), &Phrase::FACTORY);
    }
}
