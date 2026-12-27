//! Save the sequencer on the control flow. WGQ7 stores little-endian BPM,
//! shuffle, four instrument tags, and 32 selected slots. Patterns and
//! slots are in strip order, then bank order (303, 808, 909, Mono, Poly,
//! Hoover, Guitar, SuperSaw). WGQ6 ends at Guitar. WGQ5 ends at Hoover
//! and limits it to four notes.
//! WGQ4 ends at Poly, WGQ3 at Mono, and WGQ2 at 909. Keep writing
//! the oldest tagged format that can represent the rack. WGQ1 has no tags
//! and only one bank per strip in factory order.
//! Each pattern starts with the loop length in sixteenths
//! (one byte, zero for full length) and a 64-bit mask of edited steps.
//! Each set bit, lowest first, contributes one six-byte instrument edit.
//! In polyphonic banks since WGQ5, byte six of a pitched step can hold a count
//! of extra (pitch, velocity) pairs following the edit in ascending pitch
//! order. Zero means one literal key, 255 means legacy chord-mode playback.
//! The trailing Adler-32 covers everything including the version tag.
//!
//! Factory events stay in the firmware. Changing the bank order, the meaning
//! of an inherited step, or the cell encoding requires a new format version.

use crate::{
    controls::Controls,
    edit::{BassEdit, EMPTY, Edit, Phrase},
    instrument::Instrument,
};
use wavegraph_core::midi::Note;
use wavegraph_patterns::{Bank, SLOTS};
use wavegraph_sequencer::Shuffle;

const WGQ1: &[u8; 4] = b"WGQ1";
const WGQ2: &[u8; 4] = b"WGQ2";
const WGQ3: &[u8; 4] = b"WGQ3";
const WGQ4: &[u8; 4] = b"WGQ4";
const WGQ5: &[u8; 4] = b"WGQ5";
const WGQ6: &[u8; 4] = b"WGQ6";
const WGQ7: &[u8; 4] = b"WGQ7";
// Storage order is independent of the instrument picker.
const BANKS: [Instrument; Instrument::ALL.len()] = [
    Instrument::Tb303,
    Instrument::Tr808,
    Instrument::Tr909,
    Instrument::Mono,
    Instrument::Poly,
    Instrument::Hoover,
    Instrument::Guitar,
    Instrument::Supersaw,
];
const WGQ2_BANKS: usize = 3;
const WGQ3_BANKS: usize = 4;
const WGQ4_BANKS: usize = 5;
const WGQ5_BANKS: usize = 6;
const WGQ6_BANKS: usize = 7;
const WGQ5_HOOVER_VOICES: usize = 4;
const CHANNELS: usize = Bank::ACID_RACK.len();
const LEGACY_MIN: usize = WGQ1.len() + 3 + CHANNELS + CHANNELS * SLOTS * 9 + 4;
// Each pattern needs a length and an eight-byte mask, plus at most 64
// edits. The first pitch fits in the edit. Budget two bytes per remaining
// voice on every step of every bank, including inactive banks.
const HEADER: usize = WGQ7.len() + 3 + CHANNELS + CHANNELS * BANKS.len();
const EXTRAS: usize = {
    let mut sum = 0;
    let mut i = 0;
    while i < BANKS.len() {
        sum += BANKS[i].polyphony() - 1;
        i += 1;
    }
    sum
};
const MAX_BYTES: usize =
    HEADER + CHANNELS * SLOTS * (BANKS.len() * (9 + 64 * 6) + 64 * EXTRAS * 2) + 4;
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

// Parked and shortened patterns can hold literal keys outside the old
// format's range. Keys are packed, so the first unsupported index is
// enough. Index zero also catches single notes that bypass chord mode.
fn exceeds_limit(controls: &Controls, engine: Instrument, limit: usize) -> bool {
    (0..CHANNELS).any(|ch| {
        (0..SLOTS).any(|slot| {
            controls
                .patterns
                .bank_phrase(ch, engine, u8::try_from(slot).expect("16 slots"))
                .cells
                .iter()
                .any(|edit| edit.has_chord() && edit.voicing()[limit].is_some())
        })
    })
}

fn encode(controls: &Controls, out: &mut Buffer) -> Option<()> {
    let (magic, banks) = if !controls.patterns.can_omit_bank(Instrument::Supersaw) {
        (WGQ7, BANKS.as_slice())
    } else if !controls.patterns.can_omit_bank(Instrument::Guitar)
        || exceeds_limit(controls, Instrument::Hoover, WGQ5_HOOVER_VOICES)
    {
        (WGQ6, &BANKS[..WGQ6_BANKS])
    } else if !controls.patterns.can_omit_bank(Instrument::Hoover)
        || exceeds_limit(controls, Instrument::Poly, 0)
    {
        (WGQ5, &BANKS[..WGQ5_BANKS])
    } else if !controls.patterns.can_omit_bank(Instrument::Poly) {
        (WGQ4, &BANKS[..WGQ4_BANKS])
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
                encode_phrase(out, phrase, engine)?;
            }
        }
    }
    let sum = checksum(out);
    out.extend_from_slice(&sum).ok()
}

fn encode_phrase(out: &mut Buffer, phrase: &Phrase, engine: Instrument) -> Option<()> {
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
        if edit == Edit::INHERIT {
            continue;
        }
        let mut bytes = edit.bytes();
        if engine.is_polyphonic() && edit.has_chord() {
            let [Some(_), upper @ ..] = edit.voicing() else {
                return None;
            };
            let count = upper.iter().flatten().count();
            if count >= engine.polyphony() {
                return None;
            }
            bytes[5] = u8::try_from(count).ok()?;
            out.extend_from_slice(&bytes).ok()?;
            for note in upper.into_iter().flatten() {
                out.extend_from_slice(&[note.number, note.velocity]).ok()?;
            }
        } else {
            out.extend_from_slice(&bytes).ok()?;
        }
    }
    Some(())
}

fn decode_edit(data: &mut &[u8], model: usize, voices: usize) -> Option<Edit> {
    let (bytes, rest) = data.split_first_chunk::<6>()?;
    *data = rest;
    // Kits use the entire sixth byte for velocity. WGQ1..4 and the
    // monophonic banks must pass their original validation unchanged.
    if voices == 1 || bytes[5] == u8::MAX {
        return Edit::decode(model, *bytes).filter(|e| *e != Edit::INHERIT);
    }

    let mut base = *bytes;
    let extra = usize::from(core::mem::replace(&mut base[5], u8::MAX));
    if extra >= voices {
        return None;
    }
    let edit = Edit::decode(model, base)?;
    let BassEdit::Play { note, .. } = edit.bass() else {
        return None;
    };
    let mut notes = EMPTY;
    notes[0] = Some(note);
    let mut previous = note.number;
    for dest in notes[1..].get_mut(..extra)? {
        let (&[number, velocity], rest) = data.split_first_chunk()?;
        if number <= previous || number > 127 || !(1..=127).contains(&velocity) {
            return None;
        }
        *dest = Some(Note { number, velocity });
        previous = number;
        *data = rest;
    }
    Some(edit.with_voicing(notes))
}

fn patterns(
    mut data: &[u8],
    banks: Option<&[Instrument]>,
    magic: &[u8; 4],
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
            let voices = match magic {
                WGQ5 if engine == Instrument::Hoover => WGQ5_HOOVER_VOICES,
                WGQ5 | WGQ6 | WGQ7 => engine.polyphony(),
                _ => 1,
            };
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
                        *edit = decode_edit(&mut data, model, voices)?;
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
        WGQ4 => Some(&BANKS[..WGQ4_BANKS]),
        WGQ5 => Some(&BANKS[..WGQ5_BANKS]),
        WGQ6 => Some(&BANKS[..WGQ6_BANKS]),
        WGQ7 => Some(BANKS.as_slice()),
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
    patterns(data, banks, magic, |_, _, _, _, _| {})?;
    for (ch, engine) in instruments.into_iter().enumerate() {
        controls.assign(ch, engine);
    }
    controls.patterns.clear_inactive();
    patterns(data, banks, magic, |ch, engine, selected, slot, phrase| {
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

#[cfg(any(test, target_arch = "wasm32"))]
mod storage {
    use super::*;
    use core::ffi::CStr;
    use vibefm::ControlHost;

    const NAME: &CStr = c"sequencer.bin";

    /// A missing save is a normal first boot. Decode only complete reads.
    #[inline(never)]
    pub(crate) fn load(host: &mut impl ControlHost, controls: &mut Controls) -> Option<bool> {
        let size = host.size(NAME)?;
        if !(LEGACY_MIN..=MAX_BYTES).contains(&size) {
            return Some(false);
        }
        let mut buffer = [0; MAX_BYTES];
        let file = &mut buffer[..size];
        Some(host.read(NAME, file) == Some(size) && restore(controls, file).is_some())
    }

    #[inline(never)]
    pub(crate) fn save(host: &mut impl ControlHost, controls: &Controls) -> bool {
        let mut buffer = Buffer::new();
        encode(controls, &mut buffer).is_some() && host.write(NAME, &buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WGQ2_HEADER: usize = WGQ2.len() + 3 + CHANNELS + CHANNELS * WGQ2_BANKS;
    const WGQ2_MIN: usize = WGQ2_HEADER + CHANNELS * WGQ2_BANKS * SLOTS * 9 + 4;

    #[derive(Default)]
    struct Memory {
        bytes: Buffer,
        short: bool,
    }

    impl vibefm::ControlHost for Memory {
        fn set_gate(&mut self, _: bool) {}
        fn set_cv(&mut self, _: f32) {}
        fn set_encoder(&mut self, _: vibefm::Encoder, _: f32, _: bool) {}

        fn size(&mut self, _: &core::ffi::CStr) -> Option<usize> {
            (!self.bytes.is_empty()).then_some(self.bytes.len())
        }

        fn read(&mut self, _: &core::ffi::CStr, buffer: &mut [u8]) -> Option<usize> {
            let count = self.bytes.len().saturating_sub(usize::from(self.short));
            let written = buffer.get_mut(..count)?;
            written.copy_from_slice(&self.bytes[..count]);
            Some(count)
        }

        fn write(&mut self, name: &core::ffi::CStr, bytes: &[u8]) -> bool {
            assert_eq!(name, c"sequencer.bin");
            self.bytes.clear();
            self.bytes.extend_from_slice(bytes).is_ok()
        }
    }

    #[test]
    fn storage_requires_the_complete_snapshot() {
        let mut host = Memory::default();
        let mut controls = Controls::new();
        assert_eq!(storage::load(&mut host, &mut controls), None);
        controls.settings.transport.bpm = 137;
        assert!(storage::save(&mut host, &controls));
        controls.settings.transport.bpm = 99;
        host.short = true;
        assert_eq!(storage::load(&mut host, &mut controls), Some(false));
        assert_eq!(controls.settings.transport.bpm, 99);
        host.short = false;
        assert_eq!(storage::load(&mut host, &mut controls), Some(true));
        assert_eq!(controls.settings.transport.bpm, 137);
    }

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
        encode(&Controls::new(), &mut file).expect("factory bank");
        restore(&mut other, &file).expect("WGQ2");
        assert!(other.patterns.can_omit_bank(Poly));
        assert!(other.patterns.can_omit_bank(Mono));
    }

    #[test]
    fn validate_the_last_parked_synth_edit_before_switching_any_strip() {
        for (engine, magic) in [
            (Instrument::Mono, WGQ3),
            (Instrument::Poly, WGQ4),
            (Instrument::Hoover, WGQ5),
            (Instrument::Guitar, WGQ6),
            (Instrument::Supersaw, WGQ7),
        ] {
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

    fn literal(count: usize) -> Edit {
        let mut notes = EMPTY;
        for (i, (number, velocity)) in [(0, 127), (7, 1), (38, 85), (62, 49), (74, 111), (127, 2)]
            .into_iter()
            .take(count)
            .enumerate()
        {
            notes[i] = Some(Note { number, velocity });
        }
        Edit::SILENT_BASS
            .with_bass(BassEdit::Play {
                note: notes[0].expect("root"),
                gate: 8,
                slide: true,
            })
            .with_voicing(notes)
    }

    #[test]
    fn wgq5_distinguishes_single_keys_from_legacy_notes_in_a_parked_bank() {
        const WGQ5_HEADER: usize = WGQ5.len() + 3 + CHANNELS + CHANNELS * WGQ5_BANKS;
        let mut c = Controls::new();
        let mut phrase = Phrase::FACTORY;
        phrase.cells[0] = literal(1);
        phrase.cells[1] = Edit::SILENT_BASS.with_bass(phrase.cells[0].bass());
        c.patterns.restore_phrase(0, Instrument::Poly, 0, 0, phrase);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("single literal");
        assert_eq!(&file[..4], WGQ5);
        assert_eq!(
            file.len(),
            WGQ5_HEADER + CHANNELS * WGQ5_BANKS * SLOTS * 9 + 12 + 4
        );
        let offset = WGQ5_HEADER + WGQ3_BANKS * SLOTS * 9 + 9;
        assert_eq!(
            &file[offset..offset + 12],
            &[127, 0, 8, 1, 1, 0, 127, 0, 8, 1, 1, 255]
        );
        let mut other = Controls::new();
        restore(&mut other, &file).expect("unselected bank");
        other.assign(0, Instrument::Poly);
        assert_eq!(other.patterns.score.get(0, 0), &phrase);
        assert!(other.patterns.score.get(0, 0).cells[0].has_chord());
        assert!(!other.patterns.score.get(0, 0).cells[1].has_chord());

        phrase.cells[0] = literal(6);
        other.patterns.score.replace(0, 0, phrase);
        other.assign(2, Instrument::Hoover);
        encode(&other, &mut file).expect("six keys and Hoover");
        assert_eq!(&file[..4], WGQ5);
        assert_eq!(&file[7..11], &[4, 0, 5, 2]);
        restore(&mut c, &file).expect("WGQ5");
        assert_eq!(c.instrument(2), Instrument::Hoover);
        assert_eq!(c.patterns.score.get(0, 0), &phrase);
    }

    #[test]
    fn wgq6_preserves_a_parked_guitar_bank_and_full_hoover_chords() {
        use Instrument::{Guitar, Hoover, Tr909};
        let mut c = Controls::new();
        let mut file = Buffer::new();
        let mut other = Controls::new();
        c.assign(3, Guitar);
        encode(&c, &mut file).expect("Guitar assigned");
        assert_eq!(&file[..11], b"WGQ6\x7a\x00\x00\x00\x00\x01\x06");
        assert_eq!(file.len(), 39 + 448 * 9 + 4);
        restore(&mut other, &file).expect("Guitar");
        assert_eq!(other.instrument(3), Guitar);

        // The fifth and sixth Hoover notes require WGQ6 even on a
        // shortened, unselected slot in an inactive instrument bank.
        c.assign(3, Tr909);
        let mut phrase = Phrase::FACTORY;
        phrase.steps = 8;
        for count in 4..=6 {
            phrase.cells[63] = literal(count);
            c.patterns.restore_phrase(3, Hoover, 1, 15, phrase);
            encode(&c, &mut file).expect("Hoover");
            assert_eq!(&file[..4], if count == 4 { WGQ5 } else { WGQ6 });
            restore(&mut other, &file).expect("Hoover chord");
            assert_eq!(other.patterns.bank_phrase(3, Hoover, 15), &phrase);
            assert!(other.patterns.can_omit_bank(Guitar));
        }

        phrase.cells[0] = literal(6);
        c.patterns.restore_phrase(3, Guitar, 15, 15, phrase);
        encode(&c, &mut file).expect("both banks");
        restore(&mut other, &file).expect("parked banks");
        other.assign(3, Guitar);
        assert_eq!(other.patterns.slot(3), 15);
        assert_eq!(other.patterns.score.get(3, 15), &phrase);
        other.assign(3, Hoover);
        assert_eq!(other.patterns.slot(3), 1);
        assert_eq!(other.patterns.score.get(3, 15).cells[63], literal(6));
        assert_eq!(other.patterns.score.get(3, 15).cells[0], Edit::INHERIT);
    }

    #[test]
    fn malformed_final_chord_never_applies_the_earlier_banks() {
        let mut c = Controls::new();
        let mut phrase = Phrase::FACTORY;
        phrase.cells[63] = literal(4);
        c.patterns
            .restore_phrase(3, Instrument::Hoover, 15, 15, phrase);
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("last Hoover step");
        let (payload, _) = file.split_last_chunk_mut::<4>().expect("checksum");
        payload[7] = Instrument::Hoover.tag();
        let (_, last) = payload.split_last_chunk_mut::<12>().expect("last chord");
        assert_eq!(*last, [127, 0, 8, 1, 1, 3, 7, 1, 38, 85, 62, 49]);
        let mut other = Controls::new();
        for (i, value) in [
            (5, 4), // missing pair
            (5, 2), // trailing pair
            (6, 0), // repeated root
            (7, 0), // silent upper note
            (8, 6), // out of order
            (10, 128),
            (11, 128),
        ] {
            let (payload, sum) = file.split_last_chunk_mut::<4>().expect("checksum");
            let (_, last) = payload.split_last_chunk_mut::<12>().expect("last chord");
            let original = core::mem::replace(&mut last[i], value);
            *sum = checksum(payload);
            assert_eq!(restore(&mut other, &file), None);
            assert_eq!(other.instrument(0), Instrument::Tb303);
            assert!(other.patterns.can_omit_bank(Instrument::Hoover));
            let (_, tail) = file
                .split_last_chunk_mut::<16>()
                .expect("last chord and checksum");
            tail[i] = original;
        }
        // A complete fifth note still violates WGQ5 even though the
        // current engine can play it. No state may leak out of this file.
        file.truncate(file.len().checked_sub(4).expect("checksum"));
        let (_, chord) = file.split_last_chunk_mut::<12>().expect("last chord");
        chord[5] = 4;
        file.extend_from_slice(&[74, 111]).expect("fifth key");
        let sum = checksum(&file);
        file.extend_from_slice(&sum).expect("checksum");
        assert_eq!(restore(&mut other, &file), None);
        assert_eq!(other.instrument(0), Instrument::Tb303);
        assert!(other.patterns.can_omit_bank(Instrument::Hoover));
    }

    #[test]
    fn reject_counts_on_rests_and_legacy_notes_or_missing_pairs() {
        assert_eq!(decode_edit(&mut &[0, 0, 0, 0, 0, 0][..], 0, 6), None);
        assert_eq!(decode_edit(&mut &[80, 48, 6, 0, 0, 0][..], 0, 1), None);
        assert_eq!(decode_edit(&mut &[80, 48, 6, 0, 0, 1, 72][..], 0, 6), None);

        // WGQ6 and later admit a fifth Hoover key.
        let five = [127, 0, 8, 1, 1, 4, 7, 1, 38, 85, 62, 49, 74, 111];
        assert_eq!(decode_edit(&mut &five[..], 0, WGQ5_HOOVER_VOICES), None);
        assert_eq!(
            decode_edit(&mut &five[..], 0, Instrument::Hoover.polyphony()),
            Some(literal(5))
        );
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
                let edit = if engine.is_polyphonic() {
                    literal(engine.polyphony())
                } else if engine.is_melodic() {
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
                            cells: [edit; 64],
                            steps: 1,
                        },
                    );
                }
            }
        }
        encode(&c, &mut file).expect("dense score");
        assert_eq!(&file[..4], WGQ7);
        assert_eq!(file.len(), 365_103);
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
        let mut file = snapshot();
        let mut c = Controls::new();
        for end in 0..file.len() {
            assert_eq!(restore(&mut c, &file[..end]), None);
        }
        file[6] ^= 1;
        assert_eq!(restore(&mut c, &file), None);
        file[6] ^= 1;

        // Recompute the checksum to reach semantic validation, in particular
        // the very last 909 edit after the earlier 303 edits have parsed.
        let last = file.len().checked_sub(5).expect("last payload byte");
        for (index, value) in [
            (3, b'8'), // unknown format
            (3, b'7'), // mismatched format and bank count
            (3, b'6'), // mismatched format and bank count
            (3, b'5'), // mismatched format and bank count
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
            (last, 128),
        ] {
            let (payload, sum) = file.split_last_chunk_mut::<4>().expect("checksum");
            let original = core::mem::replace(&mut payload[index], value);
            *sum = checksum(payload);
            assert_eq!(restore(&mut c, &file), None);
            file[index] = original;
        }
        assert_eq!(c.settings.transport.bpm, 122);
        assert_eq!(c.patterns.shuffle.amount(), 0);
        assert_eq!(c.patterns.slots(), [0; 4]);
        assert_eq!(c.patterns.score.get(0, 0), &Phrase::FACTORY);
    }
}
