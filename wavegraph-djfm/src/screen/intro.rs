//! Two record traces move with the same head as the startup sound.
//! Reuse the original FM-1 wordmark at its native 208 x 36 resolution.

use super::*;
use crate::tracks;

impl Canvas<'_> {
    pub(super) fn intro(&mut self, block: u16) {
        // Match the FM-1 scope paper. Draw behind both records, the
        // playhead, and the lettering so the trace stays uninterrupted.
        self.0.fill(rgb565(0x000808));
        for p in (0..240).step_by(24) {
            self.rect(p, 0, 1, 240, rgb565(0x103021));
            self.rect(0, p, 240, 1, rgb565(0x103021));
        }
        self.rect(0, 120, 240, 1, rgb565(0x215539));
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
                let (left, right, _) = tracks::peak(deck, origin + y);
                let a = u16::from(left) * 33 / 255;
                let b = u16::from(right) * 33 / 255;
                self.rect(cx - a, y, 1 + a + b, 1, ink);
            }
        }
        self.rect(0, 55, 240, 1, WHITE);
        for row in 0..4 {
            self.rect(0, 52 + row, 2 * row + 1, 7 - 2 * row, WHITE);
            self.rect(239 - 2 * row, 52 + row, 2 * row + 1, 7 - 2 * row, WHITE);
        }

        // Four two-bit pixels per byte, highest pair on the left.
        let title = include_bytes!("../../../wavegraph-fm1/assets/wordmark.2bpp");
        let inks = [
            Rgb565::BLACK,
            Rgb565::new(0, 17, 4),
            Rgb565::new(0, 35, 7),
            Rgb565::new(6, 63, 15),
        ];
        for (row, packed) in title.as_chunks::<52>().0.iter().enumerate() {
            let base = (92 + row) * WIDTH + 16;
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
                        let y = 134 + row * 4;
                        self.rect(x, y, 5, 5, rgb565(0xff168a));
                        if row == 0 {
                            self.rect(x, y, 5, 1, rgb565(0xff94cf));
                        }
                    }
                }
            }
        }
    }
}
