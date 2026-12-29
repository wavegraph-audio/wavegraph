//! Exercise the production ring and projection. The Kani harnesses vary
//! independent inputs. Host tests run the same assertions on every build.
use super::*;

/// The row just before the retained interval can be anywhere in a
/// block. Even a full read containing that row must fit in one slice.
fn check_detail_block(row: u32, rgb: bool) {
    let first = DetailWindow::block_start(row, rgb);
    let rows = if rgb { 128 } else { 256 };
    assert!(first <= row && row - first < rows);
    assert!(first.is_multiple_of(rows));
    assert!(first % DETAIL_BINS + rows <= DETAIL_BINS);
}

#[cfg(kani)]
#[kani::proof]
fn detail_block_fits_the_ring() {
    check_detail_block(kani::any(), kani::any());
}

#[test]
fn every_detail_ring_offset() {
    for row in DETAIL_BINS..2 * DETAIL_BINS {
        check_detail_block(row, false);
        check_detail_block(row, true);
    }
}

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

/// Hold the source row fixed while the needle passes it. A PWV5 word
/// carries its own hue even before any PCM has arrived. Recording a
/// different spectrum later must leave that same word intact.
fn check_crossing(rate48: bool, distance: u8, word: u16, live: u8) {
    let mut trace = Trace::EMPTY;
    trace.rate48 = rate48;
    trace.detail.rgb = true;
    trace.detail.total = 512;
    trace.detail.end = 512;
    let peak = color_column(word.to_be_bytes());
    assert_eq!(u16::from(peak & 31), (word >> 2) & 31);
    if word >> 7 == 0 {
        assert_eq!(peak >> 5, 7);
        return;
    }
    assert_ne!(peak >> 5, 7);
    trace.detail.rows[256] = peak;

    let stride = trace.rate() / 75;
    let frame = 256 * stride;
    let offset = i32::from(distance);
    let travel = u32::from(distance) * stride;
    trace.position(frame - travel);
    assert_eq!(trace.display_peak(frame, offset), Some(peak));
    trace.record(frame, 0, live);
    trace.position(frame + travel);
    assert_eq!(trace.display_peak(frame, -offset), Some(peak));
    trace.position(frame - travel);
    assert_eq!(trace.display_peak(frame, offset), Some(peak));
}

#[cfg(kani)]
#[kani::proof]
fn exported_rgb_survives_the_playhead_crossing() {
    let distance: u8 = kani::any();
    kani::assume(distance <= 150);
    check_crossing(kani::any(), distance, kani::any(), kani::any());
}

#[test]
fn all_color_detail_words_across_the_needle() {
    for word in 0..=u16::MAX {
        check_crossing(false, 120, word, 31);
        check_crossing(true, 120, word, 0x7f);
    }
    for distance in 0..=150 {
        check_crossing(false, distance, 0xe07c, 0x7f);
        check_crossing(true, distance, 0x03fc, 31);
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

// A stationary needle can be waiting for both a decoded row near it
// and a much later exported row. A refill must repaint only its own bin.
fn check_refill(rate48: bool, row: u8, live: u8, export: u8) {
    let mut trace = Trace::EMPTY;
    trace.rate48 = rate48;
    let stride = trace.rate() / 75;
    let ahead = i32::from(row);
    let near = (256 + u32::from(row)) * stride;
    let far = 356 * stride;
    trace.position(256 * stride);
    trace.detail.end = 512;
    trace.detail.total = 512;
    trace.detail.rows[256 + usize::from(row)] = export;
    trace.detail.rows[356] = export;
    let fallback = Some(0xe0 | (export & 31));
    trace.record(256 * stride - 512, 0, 31);
    let before = trace.window();
    assert_eq!(trace.display_peak(near, ahead), fallback);
    trace.record(near, 0, live);
    assert_ne!(trace.window(), before);
    let hue = if live & 31 == 0 { 0xe0 } else { live & 0xe0 };
    assert_eq!(trace.display_peak(near, ahead), Some(hue | (export & 31)));
    assert_eq!(trace.display_peak(far, 100), fallback);
}

#[cfg(kani)]
#[kani::proof]
fn stopped_refill_only_colors_the_measured_future() {
    let row: u8 = kani::any();
    kani::assume((1..=14).contains(&row));
    check_refill(kani::any(), row, kani::any(), kani::any());
}

#[test]
fn refill_at_a_stationary_head() {
    for row in 1..=14 {
        for rate48 in [false, true] {
            for live in [0, 0x20, 0x39, 0x8d, 0xff] {
                check_refill(rate48, row, live, 0xff);
            }
        }
    }
}
