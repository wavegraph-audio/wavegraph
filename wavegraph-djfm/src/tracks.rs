//! Random access to two 128-beat arrangements in program flash.
//!
//! A beat occupies 3 * 2^12 samples and exactly one Q32 turn.
//! The next seven bits count beats.
//! Keeping the phase in this form also gives the beat effects their clock.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Each table is indexed by a bounded field in the phase or an 8-bit sample code."
)]

use wavegraph_core::sample::I24;
use wavegraph_ui::embedded_graphics::{pixelcolor::Rgb565, pixelcolor::raw::RawU16};

const SOUND: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/beats.bin"));
const ORDER: &[u8; 256] = include_bytes!(concat!(env!("OUT_DIR"), "/sequence.bin"));
const LEVELS: &[u8; 512] = include_bytes!(concat!(env!("OUT_DIR"), "/lut.bin"));
const TRACE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/peaks.bin"));

fn beat(deck: usize, index: usize) -> usize {
    usize::from(ORDER[deck * 128 + (index & 127)])
}

/// The overview and the moving trace address the exact same recorded hits.
pub(crate) fn peak(deck: usize, row: u16) -> (u8, u8, Rgb565) {
    let r = usize::from(row);
    let i = (beat(deck, r >> 5) * 32 + (r & 31)) * 4;
    let color = RawU16::new(u16::from_le_bytes([TRACE[i + 2], TRACE[i + 3]]));
    (TRACE[i], TRACE[i + 1], color.into())
}

#[inline]
fn decode(code: u8) -> i32 {
    let i = usize::from(code) * 2;
    i32::from(i16::from_le_bytes([LEVELS[i], LEVELS[i + 1]]))
}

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
    let a = decode(SOUND[base + offset]);
    let b = decode(SOUND[base + (offset + 1).min(12287)]);

    // Q15 times a Q8 weight is Q23. The adjacent-sample difference
    // is at most 65,535 and the interpolant lies between the two ends.
    let f = (index & 255).cast_signed();
    I24::new_unchecked((a << 8) + (b - a) * f)
}

#[cfg(test)]
mod tests {
    use super::*;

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
