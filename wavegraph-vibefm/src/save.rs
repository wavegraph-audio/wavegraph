//! Save the sequencer on the control flow. WGQ1 stores little-endian BPM,
//! shuffle amount, and four selected slots, followed by patterns in channel
//! and slot order. Each pattern starts with the loop length in sixteenths
//! (one byte, zero for full length) and a 64-bit mask of edited steps.
//! Each set bit, lowest first, contributes one six-byte instrument edit.
//! The trailing Adler-32 covers everything including the version tag.
//!
//! Factory events stay in the firmware. Changing the bank order, the meaning
//! of an inherited step, or the cell encoding requires a new format version.

use crate::{
    controls::Controls,
    edit::{Edit, Phrase},
};
use wavegraph_patterns::{Bank, SLOTS};
use wavegraph_sequencer::Shuffle;

const MAGIC: &[u8; 4] = b"WGQ1";
const CHANNELS: usize = Bank::ACID_RACK.len();
const HEADER: usize = MAGIC.len() + 2 + 1 + CHANNELS;
const MIN_BYTES: usize = HEADER + CHANNELS * SLOTS * 9 + 4;
const MAX_BYTES: usize = MIN_BYTES + CHANNELS * SLOTS * 64 * 6;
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
    out.clear();
    out.extend_from_slice(MAGIC).ok()?;
    out.extend_from_slice(&controls.settings.transport.bpm.to_le_bytes())
        .ok()?;
    out.push(controls.patterns.shuffle.amount()).ok()?;
    out.extend_from_slice(&controls.patterns.slots()).ok()?;

    for phrase in controls.patterns.score.iter() {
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
    }
    let sum = checksum(out);
    out.extend_from_slice(&sum).ok()
}

fn patterns(mut data: &[u8], mut visit: impl FnMut(usize, u8, Phrase)) -> Option<()> {
    for ch in 0..CHANNELS {
        for slot in 0..SLOTS {
            let (&steps, rest) = data.split_first()?;
            if steps != 0 && steps >= Bank::ACID_RACK[ch].clip(slot)?.bars.checked_mul(16)? {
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
                    *edit = Edit::decode(ch, *bytes).filter(|e| *e != Edit::INHERIT)?;
                    data = rest;
                }
            }
            visit(
                ch,
                u8::try_from(slot).ok()?,
                Phrase {
                    cells: pattern,
                    steps,
                },
            );
        }
    }
    data.is_empty().then_some(())
}

fn restore(controls: &mut Controls, file: &[u8]) -> Option<()> {
    if !(MIN_BYTES..=MAX_BYTES).contains(&file.len()) {
        return None;
    }
    let (data, sum) = file.split_last_chunk()?;
    if checksum(data) != *sum {
        return None;
    }
    let (tempo, data) = data.strip_prefix(MAGIC)?.split_first_chunk()?;
    let bpm = u16::from_le_bytes(*tempo);
    let (&amount, data) = data.split_first()?;
    let shuffle = Shuffle::new(amount)?;
    let (slots, data) = data.split_first_chunk::<CHANNELS>()?;
    if !(30..=300).contains(&bpm) || slots.iter().any(|&s| usize::from(s) >= SLOTS) {
        return None;
    }

    // Validate the complete immutable payload before changing even the first
    // pattern. Replaying that parse needs only one pattern of working space
    // instead of another 24 KiB score on the Wasm stack.
    patterns(data, |_, _, _| {})?;
    patterns(data, |ch, slot, pattern| {
        controls.patterns.score.replace(ch, slot, pattern);
    })?;
    for (ch, &slot) in slots.iter().enumerate() {
        controls.patterns.select(ch, slot);
    }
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
    pub(crate) fn load(controls: &mut Controls) -> Option<bool> {
        // SAFETY: the name is a static, nul-terminated string.
        let size = unsafe { vibe_store_size(NAME.as_ptr()) };
        if size == -1 {
            return None;
        }
        let mut buffer = [0; MAX_BYTES];
        let Some(file) = usize::try_from(size)
            .ok()
            .filter(|&n| n >= MIN_BYTES)
            .and_then(|n| buffer.get_mut(..n))
        else {
            return Some(false);
        };
        // SAFETY: SDK storage is synchronous. The exclusive output slice has
        // exactly the checked capacity passed to the SDK.
        let read = unsafe { vibe_store_read(NAME.as_ptr(), file.as_mut_ptr(), size) };
        Some(read == size && restore(controls, file).is_some())
    }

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
        assert_eq!(file.len(), MIN_BYTES + 3 * 6);
        assert_eq!(&file[..HEADER], b"WGQ1\x2c\x01\x64\x00\x01\x0e\x0f");
        assert_eq!(&file[HEADER..HEADER + 9], &[15, 1, 0, 0, 0, 0, 0, 0, 128]);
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
    fn empty_and_dense_scores_reach_the_file_size_bounds() {
        let mut c = Controls::new();
        let mut file = Buffer::new();
        encode(&c, &mut file).expect("empty score");
        assert_eq!(file.len(), MIN_BYTES);
        restore(&mut c, &file).expect("minimum");
        for ch in 0..CHANNELS {
            let silent = if ch < 2 {
                Edit::SILENT_BASS
            } else {
                Edit::SILENT_KIT
            };
            for slot in 0..SLOTS {
                c.patterns.score.replace(
                    ch,
                    u8::try_from(slot).expect("slot"),
                    Phrase {
                        cells: [silent; 64],
                        steps: 1,
                    },
                );
            }
        }
        encode(&c, &mut file).expect("dense score");
        assert_eq!(file.len(), MAX_BYTES);
        let mut other = Controls::new();
        restore(&mut other, &file).expect("maximum");
        assert!(other.patterns.score.iter().eq(c.patterns.score.iter()));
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
            (3, b'2'),
            (4, 45), // 301 BPM
            (6, 101),
            (10, 16),
            (HEADER, 65),    // invalid loop
            (HEADER + 1, 3), // missing edit
            (HEADER + 1, 0), // trailing edit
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
