//! Rotate each detail lane clockwise, keeping deck A to the left of B.
//! In the desktop view positive samples rise above the axis. Here they
//! extend to the right and future samples arrive from below.
use super::*;
use crate::tracks;

const ROWS: u16 = 4096;
const COLUMNS: u16 = 234;

/// Fit one complete 32-bar loop between the three-pixel margins.
pub(super) fn cursor(row: u16) -> u16 {
    ((u32::from(row) * u32::from(COLUMNS)) / u32::from(ROWS))
        .try_into()
        .expect("track column")
}

impl Canvas<'_> {
    pub(super) fn overview(&mut self, i: usize, y: u16, old: u16, new: u16, full: bool) -> Area {
        // Only columns swept by the playhead change shade. Expand by one
        // on each side for the black keyline and restore both ends on wrap.
        let (first, end) = if full {
            (0, COLUMNS)
        } else {
            (
                old.min(new).saturating_sub(1),
                (old.max(new) + 2).min(COLUMNS),
            )
        };
        let ink = DECK[i];
        let dim = Rgb565::new(ink.r() / 3, ink.g() / 3, ink.b() / 3);
        self.rect(3 + first, y, end - first, 10, Rgb565::BLACK);
        for column in first..end {
            // Partition the 4096 bins into contiguous intervals of 17 or 18.
            // Their mean peak shows changes in density between the kicks.
            let edge = |k: u16| {
                u16::try_from((u32::from(k) * u32::from(ROWS)).div_ceil(u32::from(COLUMNS)))
                    .expect("track row")
            };
            let (a, b) = (edge(column), edge(column + 1));
            let sum: u16 = (a..b)
                .map(|row| {
                    let (low, high, _) = tracks::peak(i, row);
                    u16::from(low.max(high))
                })
                .sum();
            let size = (sum / (b - a)).div_ceil(40).min(4);
            self.rect(
                column + 3,
                y + 5 - size,
                1,
                2 * size,
                if column < new { dim } else { ink },
            );
        }
        self.rect(2 + new, y, 3, 10, Rgb565::BLACK);
        self.rect(3 + new, y, 1, 10, Rgb565::WHITE);
        Area::new(3 + first, y, end - first, 10)
    }

    pub(super) fn wave(&mut self, i: usize, top: u16, row: u16, d: Settings) -> Area {
        let x = if i == 0 { RAIL } else { 120 };
        let axis = if i == 0 { 35 } else { 36 };
        let lane = if i == 0 { 0..71 } else { 1..72 };
        let data = &mut self.0[usize::from(top) * WIDTH..];
        // The common display clock covers 32 rows per beat at 128 BPM.
        // At pitch p in tenths of a percent each output row spans
        // (1000 + p) / 1000 source bins. Carry the fractional remainder
        // across the lane, including before the fixed playhead.
        let rate = u32::try_from(1000 + i32::from(d.pitch)).expect("positive tempo");
        let wrap = 1000 * u32::from(ROWS);
        let mut position = wrap + 1000 * u32::from(row) + 500 - rate * u32::from(HEAD - top);
        for (n, pixels) in data.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
            let line = &mut pixels[usize::from(x)..usize::from(x) + 72];
            let index =
                |p: u32| u16::try_from((p / 1000) % u32::from(ROWS)).expect("cyclic peak bin");
            let bin = index(position);
            position += rate;

            // At most two source bins can pass under one row at +8%.
            // Keep both extrema, coloring the result by the louder attack.
            let (mut low, mut high, mut color) = tracks::peak(i, bin);
            let next = index(position);
            let second = (bin + 1) % ROWS;
            let mut tick = bin;
            if next != bin && next != second {
                let (left, right, accent) = tracks::peak(i, second);
                if left.max(right) > low.max(high) {
                    color = accent;
                }
                low = low.max(left);
                high = high.max(right);
                if second.is_multiple_of(32) {
                    tick = second;
                }
            }
            // At slow tempos duplicate a sample but never thicken the grid.
            let beat = next != bin && tick.is_multiple_of(32);
            let bar = beat && tick.is_multiple_of(128);
            line[lane.clone()].fill(if bar {
                rgb565(0x3d4c56)
            } else if beat {
                rgb565(0x253138)
            } else {
                Rgb565::BLACK
            });
            if beat {
                let len = if bar { 6 } else { 3 };
                let tick = if i == 0 {
                    &mut line[..len]
                } else {
                    &mut line[72 - len..]
                };
                tick.fill(if bar { DECK[i] } else { MUTED });
            }

            // Reserve 34 pixels on each side. Use recorded level so the
            // DJ can line up a muted record before bringing up its gain.
            if low.max(high) > 0 {
                let extent = |v: u8| (34 * usize::from(v) + 127) / 255;
                line[axis - extent(low)..=axis + extent(high)].fill(color);
            }
            let distance = n.abs_diff(usize::from(HEAD - top));
            if distance == 0 {
                line.fill(Rgb565::WHITE);
            } else if distance < 5 {
                if i == 0 {
                    line[..5 - distance].fill(Rgb565::WHITE);
                } else {
                    line[67 + distance..].fill(Rgb565::WHITE);
                }
            }
        }
        Area::new(x, top, 72, 240 - top)
    }
}
