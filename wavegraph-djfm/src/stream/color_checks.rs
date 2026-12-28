//! Exercise the production ring and projection. The Kani harnesses vary
//! independent inputs. Host tests run the same assertions on every build.
use super::*;

/// A slot can be reused every 256 bins. Describe membership in 64-frame
/// producer runs instead of repeating the reader's rounded end calculation.
fn check_slot(first: u32, runs: u32, bin: u32, byte: u8) {
    let mut trace = Trace::EMPTY;
    trace.first_bin = first;
    trace.end = runs;
    trace.columns[usize::from(bin.to_le_bytes()[0])] = byte;

    // Widen to include the last representable bin and its successor.
    // The first run must have arrived, and the first run of the next
    // bin using this slot must not have arrived yet.
    let start = 8 * u64::from(bin);
    let end = u64::from(runs);
    let present = first <= bin && start < end && end <= start + 8 * 256;
    assert_eq!(trace.decoded(bin), present.then_some(byte));
}

/// Place the playhead at row 256. Offsets -150..150 cover both halves
/// of the four-second PWV3 viewport. Every export byte is legal, including
/// intensity bits that look like the code for an unrelated spectrum.
fn check_color(rate48: bool, row: u16, export: u8, live: u8) {
    let stride = if rate48 { 640 } else { 588 };
    let frame = u32::from(row) * stride;
    let offset = i32::from(row) - 256;
    let mut trace = Trace::EMPTY;
    trace.rate48 = rate48;
    trace.position(256 * stride);
    trace.detail.total = 512;
    trace.detail.end = 512;
    trace.detail.rows[usize::from(row)] = export;

    // The first silent run has no spectrum. Hold the cursor and upper
    // bound fixed, then publish a measurement at that same source frame.
    trace.overview[0] = 31; // Already measured, so the overview cannot change.
    trace.record(frame, 0, 0);
    let before = trace.window();
    let height = export & 31;
    assert_eq!(trace.display_peak(frame, offset), Some(0xe0 | height));
    trace.record(frame, 0, live);
    let hue = if live & 31 == 0 { 7 } else { live >> 5 };
    assert_eq!(trace.display_peak(frame, offset), Some(hue << 5 | height));
    if hue != 7 && height != 0 {
        assert_ne!(trace.window(), before);
    }
}

/// The maximum operation is used for forward runs, reverse fills, and
/// the bins sharing one LCD row. Do not let a tied fallback hide color.
fn check_winner(a: u8, b: u8) {
    let winner = if prefer_peak(a, b) { b } else { a };
    let height = (a & 31).max(b & 31);
    assert_eq!(winner & 31, height);
    if height != 0 && (a & 31 == height && a < 224 || b & 31 == height && b < 224) {
        assert!(winner < 224);
    }
}

#[cfg(kani)]
#[kani::proof]
fn only_resident_slots_supply_spectrum() {
    check_slot(kani::any(), kani::any(), kani::any(), kani::any());
}

#[cfg(kani)]
#[kani::proof]
fn visible_export_uses_the_matching_spectrum() {
    let row: u16 = kani::any();
    kani::assume((106..406).contains(&row));
    check_color(kani::any(), row, kani::any(), kani::any());
}

#[cfg(kani)]
#[kani::proof]
fn measured_peak_wins_equal_heights() {
    check_winner(kani::any(), kani::any());
}

#[test]
fn all_packed_heights_and_hues() {
    for a in 0..=u8::MAX {
        for b in 0..=u8::MAX {
            check_winner(a, b);
            check_color(false, 106, a, b);
            check_color(true, 405, a, b);
        }
    }
}

#[test]
fn all_visible_export_offsets_and_ring_boundaries() {
    for row in 106..406 {
        for rate48 in [false, true] {
            check_color(rate48, row, 0xeb, 0x71);
        }
    }
    for first in [0, 1, 255, 256, 257, u32::MAX] {
        for runs in [0, 1, 8, 9, 2047, 2048, 2049, u32::MAX] {
            for bin in [0, 1, 255, 256, 257, u32::MAX / 8, u32::MAX] {
                check_slot(first, runs, bin, 0x51);
            }
        }
    }
}
