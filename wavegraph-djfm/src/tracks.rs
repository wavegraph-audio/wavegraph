//! Random access to two 128-beat arrangements in program flash.
//!
//! A beat occupies 3 * 2^12 samples and exactly one Q32 turn.
//! The next seven bits count beats.
//! Keeping the phase in this form also gives the beat effects their clock.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Each table is indexed by a bounded field in the phase or an 8-bit sample code."
)]

#[cfg(not(all(target_os = "none", feature = "browser")))]
use wavegraph_core::sample::I24;
use wavegraph_ui::embedded_graphics::{pixelcolor::Rgb565, pixelcolor::raw::RawU16};

#[cfg(any(not(feature = "browser"), test))]
const SOUND: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/beats.bin"));
#[cfg(not(all(target_os = "none", feature = "browser")))]
const ORDER: &[u8; 256] = include_bytes!(concat!(env!("OUT_DIR"), "/sequence.bin"));
const LEVELS: &[u8; 512] = include_bytes!(concat!(env!("OUT_DIR"), "/lut.bin"));
#[cfg(not(all(target_os = "none", feature = "browser")))]
const TRACE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/peaks.bin"));

#[cfg(not(all(target_os = "none", feature = "browser")))]
fn beat(deck: usize, index: usize) -> usize {
    usize::from(ORDER[deck * 128 + (index & 127)])
}

#[cfg(not(all(target_os = "none", feature = "browser")))]
/// The overview and the moving trace address the exact same recorded hits.
pub(crate) fn peak(deck: usize, row: u16) -> (u8, u8, Rgb565) {
    let r = usize::from(row);
    let i = (beat(deck, r >> 5) * 32 + (r & 31)) * 4;
    let color = RawU16::new(u16::from_le_bytes([TRACE[i + 2], TRACE[i + 3]]));
    (TRACE[i], TRACE[i + 1], color.into())
}

/// Map the two twelve-beat windows to their shared 64-byte strips.
/// The second window begins ten beats into the second recording.
#[cfg(feature = "browser")]
pub(crate) fn intro_peak(deck: usize, row: u16) -> (u8, u8) {
    let trace = include_bytes!(concat!(env!("OUT_DIR"), "/intro.bin"));
    let r = usize::from(row);
    let offset = (r >> 5).wrapping_sub(deck * 10);
    if offset >= 12 {
        return (0, 0);
    }
    let hit = usize::from(trace[deck * 12 + offset]);
    let i = 24 + hit * 64 + (r & 31) * 2;
    (trace[i], trace[i + 1])
}

// The USB deck view renders ANLZ data. No built-in record is loaded.
#[cfg(all(target_os = "none", feature = "browser"))]
pub(crate) fn peak(_: usize, _: u16) -> (u8, u8, Rgb565) {
    (0, 0, RawU16::new(0).into())
}

#[cfg(all(target_os = "none", feature = "browser"))]
pub(crate) fn sample(_: usize, _: u64) -> wavegraph_core::sample::I24 {
    wavegraph_core::sample::I24::default()
}

#[inline]
fn decode(code: u8) -> i32 {
    let i = usize::from(code) * 2;
    i32::from(i16::from_le_bytes([LEVELS[i], LEVELS[i + 1]]))
}

/// The browser bank stores 12,288 / 256 = 48 page numbers per beat.
/// The high bits of the absolute sample index select a page. Its last
/// byte repeats the next sample, so both taps use a single lookup even
/// when scratching backwards across a page boundary.
#[cfg(all(feature = "browser", not(target_os = "none")))]
#[inline]
fn taps(at: usize) -> (u8, u8) {
    const INDEX: &[u8; 36 * 48 * 2] = include_bytes!(concat!(env!("OUT_DIR"), "/index.bin"));
    const PAGES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pages.bin"));
    let i = 2 * (at >> 8);
    let page = u16::from_le_bytes([INDEX[i], INDEX[i + 1]]);
    let offset = usize::from(page) * 257 + (at & 255);
    (PAGES[offset], PAGES[offset + 1])
}

#[cfg(not(all(target_os = "none", feature = "browser")))]
/// Linear interpolation in decoded amplitude keeps the slope independent
/// of the compander. Both endpoints of every recorded beat are zero, so
/// the successor of the last sample can be read from the same beat.
#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Extract fields of a wrapping 39-bit record position."
)]
pub(crate) fn sample(deck: usize, pos: u64) -> I24 {
    // The low word is the fraction of a beat. Drop its two lowest bits
    // so the product with three fits u32. The result has 30 fraction
    // bits. Retaining 12 bits of index and 8 of weight costs less than
    // 1/256 of a sample plus the initial 3/2^18 sample truncation.
    let base = beat(deck, (pos >> 32) as usize) * 12288;
    let index = (((pos as u32) >> 2) * 3) >> 10;
    let offset = (index >> 8) as usize;
    #[cfg(feature = "browser")]
    let (a, b) = taps(base + offset);
    #[cfg(not(feature = "browser"))]
    let (a, b) = (SOUND[base + offset], SOUND[base + (offset + 1).min(12287)]);
    let (a, b) = (decode(a), decode(b));

    // Q15 times a Q8 weight is Q23. The adjacent-sample difference
    // is at most 65,535 and the interpolant lies between the two ends.
    let f = (index & 255).cast_signed();
    I24::new_unchecked((a << 8) + (b - a) * f)
}

/// One trajectory shared by the display and the two interpolation taps.
/// A key counts sixteenths of a sample in the 16 kHz startup texture.
#[cfg(feature = "browser")]
pub(crate) fn head(block: u16) -> i32 {
    let keys = include_bytes!(concat!(env!("OUT_DIR"), "/head.bin"));
    let i = usize::from(block.min(350)) * 2;
    i32::from(u16::from_le_bytes([keys[i], keys[i + 1]]))
}

#[cfg(feature = "browser")]
pub(crate) fn scratch(block: u16, output: &mut wavegraph_fm1_core::OutputBlock) {
    let source = include_bytes!(concat!(env!("OUT_DIR"), "/groove.bin"));
    let start = head(block);
    let travel = head(block + 1) - start;
    // One key unit is 1/16 sample. Interpolating over 128 frames
    // makes the phase Q11. Fade near zero speed to avoid a DC step.
    let gain = travel.abs().min(192);
    let mut phase = start * 128;
    for frame in output {
        let i = usize::try_from(phase >> 11).expect("within the groove");
        let a = decode(source[i]);
        let b = decode(source[i + 1]);
        let pcm = a + (((b - a) * (phase & 2047)) >> 11);
        *frame = [pcm * gain / 4; 2];
        phase += travel;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "browser")]
    #[test]
    fn splash_preserves_both_extrema_for_every_head_position() {
        for block in 0..=350 {
            let shift = u16::try_from(head(block) / 512).expect("scratch trajectory");
            for (deck, start) in [(0, shift), (1, 456 - shift)] {
                for row in start..start + 240 {
                    let (left, right, _) = peak(deck, row);
                    assert_eq!(intro_peak(deck, row), (left, right));
                }
            }
        }
    }

    #[cfg(feature = "browser")]
    #[test]
    fn every_packed_interpolation_pair_matches_the_original() {
        for (i, beat) in SOUND.as_chunks::<12288>().0.iter().enumerate() {
            for j in 0..12288 {
                assert_eq!(taps(i * 12288 + j), (beat[j], beat[(j + 1).min(12287)]));
            }
        }
    }

    #[test]
    fn every_scroll_row_matches_the_decoded_record_in_both_directions() {
        assert_eq!(SOUND.len(), 36 * 12288);
        assert_eq!(TRACE.len(), 36 * 32 * 4);
        for deck in 0..2 {
            for row in 0..4096_u16 {
                // Each row spans 384 stored samples. Pick the first Q32
                // position at or above each exact sample, rounded up to a
                // multiple of four so the player's first shift is exact.
                let start = u64::from(row) << 27;
                let (mut low, mut high) = (0, 0);
                for j in 0..384_u64 {
                    let pos = start + ((j << 30).div_ceil(12288) << 2);
                    let x = sample(deck, pos).inner();
                    low = low.min(x);
                    high = high.max(x);
                }
                let (left, right, _) = peak(deck, row);
                assert_eq!(
                    (u32::from(left), u32::from(right)),
                    (low.unsigned_abs() >> 15, high.unsigned_abs() >> 15)
                );
                let backwards = start.wrapping_sub(1 << 39);
                assert_eq!(sample(deck, start), sample(deck, backwards));
                if row % 32 == 0 {
                    assert_eq!(sample(deck, start), I24::SILENCE);
                    assert_eq!(sample(deck, start.wrapping_sub(1)), I24::SILENCE);
                }
            }
        }
    }
}
