//! Two record traces move with the same head as the startup sound.
//! Reuse the original FM-1 wordmark at its native 208 x 36 resolution.

use super::*;
use crate::tracks;

impl<P: Stored> Canvas<'_, P> {
    pub(super) fn intro(&mut self, block: u16) {
        // Keep the green FM-1 grid behind both records and the lettering.
        self.0.fill(GLASS.into());
        for p in (0..240).step_by(24) {
            self.rect(p, 0, 1, 240, GRID);
            self.rect(0, p, 240, 1, GRID);
        }
        self.rect(0, 120, 240, 1, GRID_CENTER);
        let shift = u16::try_from(tracks::head(block) / 512).expect("half a row per ms");
        for (deck, ink) in DECK.into_iter().enumerate() {
            let (cx, origin) = if deck == 0 {
                (78, shift)
            } else {
                (162, 456 - shift)
            };
            for y in 0..240 {
                if (89..=168).contains(&y) {
                    continue;
                }
                let (left, right) = tracks::intro_peak(deck, origin + y);
                let a = u16::from(left) * 33 / 255;
                let b = u16::from(right) * 33 / 255;
                self.rect(cx - a, y, 1 + a + b, 1, ink);
            }
        }

        self.wordmark(92);
    }

    pub(super) fn wordmark(&mut self, top: u16) {
        // Four two-bit pixels per byte, highest pair on the left.
        let title = include_bytes!("../../../wavegraph-fm1/assets/wordmark.2bpp");
        let inks = [BLACK, LOGO_SHADOW, LOGO_BODY, LOGO_EDGE].map(P::from);
        for (row, packed) in title.as_chunks::<52>().0.iter().enumerate() {
            let base = (usize::from(top) + row) * WIDTH + 16;
            for x in 0..208 {
                let ink = (packed[x / 4] >> (6 - 2 * (x % 4))) & 3;
                if ink != 0 {
                    self.0[base + x] = inks[usize::from(ink)];
                }
            }
        }

        self.model(top + 42);
    }

    /// Native 26-row DJFM lettering. Shift one pixel per four rows for
    /// the faceplate slant. The widest scanline fits within x = 66..174.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Row is in 0..26, and both callers leave at least 32 rows."
    )]
    fn model(&mut self, top: u16) {
        for row in 0_u16..26 {
            let x = 66 + (25 - row) / 4;
            let y = top + row;
            let ink = if row == 0 { HIGHLIGHT } else { MODEL };
            let edge = row.min(25 - row);
            let corner = [5, 3, 2, 1, 1, 0][usize::from(edge.min(5))];

            // D and J share a rounded outer shoulder. Leave the counters
            // untouched so the startup grid shows through the lettering.
            if edge < 5 {
                self.rect(x, y, 23 - corner, 1, ink);
            } else {
                self.rect(x, y, 6, 1, ink);
                self.rect(x + 17, y, 6, 1, ink);
            }
            if row < 5 {
                self.rect(x + 28, y, 19, 1, ink);
            } else if row < 21 {
                self.rect(x + 41, y, 6, 1, ink);
                if row >= 16 {
                    self.rect(x + 27, y, 6, 1, ink);
                }
            } else {
                self.rect(x + 27 + corner, y, 20 - 2 * corner, 1, ink);
            }

            // F has a shorter second arm. M's diagonals close at its
            // midpoint, leaving both outer stems vertical before shear.
            let width = match row {
                0..=4 => 19,
                10..=14 => 16,
                _ => 6,
            };
            self.rect(x + 51, y, width, 1, ink);
            self.rect(x + 74, y, 6, 1, ink);
            self.rect(x + 96, y, 6, 1, ink);
            if row < 17 {
                let inset = 2 + 2 * row / 3;
                self.rect(x + 74 + inset, y, 5, 1, ink);
                self.rect(x + 97 - inset, y, 5, 1, ink);
            }
        }
    }
}
