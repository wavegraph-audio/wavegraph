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

        // Five columns per glyph. Shift the upper rows right to give
        // the model lettering the forward lean of the FM-1 faceplate.
        let letters: [[u8; 7]; 4] = [
            [30, 27, 25, 25, 25, 27, 30],
            [31, 3, 3, 3, 3, 27, 14],
            [31, 24, 24, 30, 24, 24, 24],
            [17, 27, 31, 31, 21, 17, 17],
        ];
        for (index, letter) in (0_u16..).zip(letters) {
            for (row, bits) in (0_u16..).zip(letter) {
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        let x = 69 + index * 24 + col * 4 + (6 - row) * 2;
                        let y = top + 42 + row * 4;
                        self.rect(x, y, 5, 5, MODEL);
                        if row == 0 {
                            self.rect(x, y, 5, 1, HIGHLIGHT);
                        }
                    }
                }
            }
        }
    }
}
