//! Compose the first faceplate in LCD order. A control can overlap
//! several strips, but each LCD pixel leaves the compositor just once.

use crate::{capture::WIDTH, scope::Window};

type Pixel = [u8; 2];

/// Reserve one full-width work tile beside the outgoing strip. Even
/// a seam spanning the panel can then use the same path as a dial.
pub(super) fn strips(height: u16, capacity: usize) -> impl Iterator<Item = Window> {
    Window::new(0, 0, WIDTH, usize::from(height)).strips(capacity / 2)
}

pub(super) struct Strip<'a> {
    area: Window,
    pub(super) pixels: &'a mut [Pixel],
}

impl<'a> Strip<'a> {
    /// Start with the housing color. The spaces between controls are
    /// already finished when the strip is sent to the LCD.
    pub(super) fn begin(
        area: Window,
        buffer: &'a mut [Pixel],
        paper: Pixel,
    ) -> (Self, &'a mut [Pixel]) {
        let len = area.width.checked_mul(area.height).expect("LCD strip");
        let (pixels, scratch) = buffer.split_at_mut(len);
        pixels.fill(paper);
        (Self { area, pixels }, scratch)
    }

    /// Skip control state calculations on unrelated strips.
    pub(super) fn overlaps(&self, y: u16, height: u16) -> bool {
        let rows = Window::new(0, y.into(), WIDTH, height.into());
        self.area.intersection(rows).is_some()
    }

    /// Draw only the tile rows visible in this strip. The callback gets
    /// the first row relative to the tile, so a glyph or dial crossing a
    /// strip boundary continues at exactly the next row.
    pub(super) fn layer(
        &mut self,
        (x, y, w, h): (u16, u16, u16, u16),
        scratch: &mut [Pixel],
        draw: impl FnOnce(&mut [Pixel], u16, u16),
    ) {
        let tile = Window::new(x.into(), y.into(), w.into(), h.into());
        let Some(cut) = self.area.intersection(tile) else {
            return;
        };
        // Strips span the whole LCD. Tiles retain their original pitch.
        assert_eq!(cut.width, tile.width);
        let offset = cut.y.saturating_sub(tile.y);
        let len = cut.width.checked_mul(cut.height).expect("LCD tile");
        let pixels = &mut scratch[..len];
        draw(
            pixels,
            u16::try_from(offset).expect("tile row"),
            u16::try_from(cut.height).expect("tile height"),
        );

        // The source rows are tightly packed. Place each one at the
        // corresponding column of the full-width destination row.
        let first = cut.y.saturating_sub(self.area.y);
        let (rows, _) = self.pixels.as_chunks_mut::<WIDTH>();
        let mut rows = rows.iter_mut().skip(first);
        for source in pixels.chunks_exact(cut.width) {
            let row = rows.next().expect("row inside strip");
            row[cut.x..][..cut.width].copy_from_slice(source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Strip, WIDTH, strips};
    use crate::scope::Damage;

    #[test]
    fn first_scope_continues_below_the_last_control_strip() {
        const CAPACITY: usize = 8 * WIDTH;
        let controls = strips(96, CAPACITY);
        let damage = Damage::full(96..WIDTH, None);
        let scope = damage.windows().flat_map(|area| area.strips(CAPACITY));

        let mut next = 0_usize;
        let mut transfers = 0_usize;
        for area in controls.chain(scope) {
            assert_eq!((area.x, area.y, area.width), (0, next, WIDTH));
            assert_eq!(area.height, if next < 96 { 4 } else { 8 });
            next = next.saturating_add(area.height);
            transfers = transfers.saturating_add(1);
        }
        assert_eq!(next, WIDTH);
        assert_eq!(transfers, 42);
    }

    #[test]
    fn overlapping_tiles_match_a_single_pass_in_display_order() {
        // End with a short strip. The second tile covers part of the
        // first and its local row number must survive each boundary.
        let mut buffer = [[0xff; 2]; 8 * WIDTH];
        let mut next = 0_usize;
        for area in strips(15, buffer.len()) {
            assert_eq!(area.y, next);
            let (mut strip, scratch) = Strip::begin(area, &mut buffer, [0; 2]);
            assert_eq!(strip.overlaps(0, 4), next == 0);
            assert_eq!(strip.overlaps(12, 3), next == 12);
            strip.layer((0, 2, 240, 10), scratch, |pixels, _, _| {
                pixels.fill([1; 2]);
            });
            strip.layer((145, 3, 90, 11), scratch, |pixels, dy, _| {
                let mut line = u8::try_from(dy).expect("tile row");
                for row in pixels.as_chunks_mut::<90>().0 {
                    row.fill([2, line]);
                    line = line.saturating_add(1);
                }
            });
            for row in strip.pixels.as_chunks::<WIDTH>().0 {
                for (x, &pixel) in row.iter().enumerate() {
                    let expected = if (145..235).contains(&x) && (3..14).contains(&next) {
                        let local = next.saturating_sub(3);
                        [2, u8::try_from(local).expect("local row")]
                    } else if (2..12).contains(&next) {
                        [1; 2]
                    } else {
                        [0; 2]
                    };
                    assert_eq!(pixel, expected, "column {x}, row {next}");
                }
                next = next.saturating_add(1);
            }
        }
        assert_eq!(next, 15);
    }
}
