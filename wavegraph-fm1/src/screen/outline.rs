//! March a dashed line clockwise around the four margins reserved for EDIT.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "All sides fit the 240-pixel LCD, with a three-pixel margin on each edge."
)]
use crate::scope::Window;

pub(super) const EDGE: usize = 3;
const PERIOD: usize = 12;
const DASH: usize = 8;

/// At 100 Hz, four ticks per pixel gives 25 pixels/s even if a frame is skipped.
pub(super) fn phase(tick: u32) -> usize {
    (tick >> 2) as usize % PERIOD
}

#[derive(Clone, Copy)]
pub(super) struct Side {
    pub(super) area: Window,
    offset: usize,
    reverse: bool,
}

/// Each side owns its leading corner, so every border pixel is sent once.
/// The two horizontal runs have length w = width - EDGE, likewise for h.
/// Both the scope and the mixer have a whole number of periods in 2*(w+h).
pub(super) fn sides(bounds: Window) -> [Side; 4] {
    let Window {
        x,
        y,
        width,
        height,
    } = bounds;
    let w = width - EDGE;
    let h = height - EDGE;
    [
        Side {
            area: Window::new(x, y, w, EDGE),
            offset: 0,
            reverse: false,
        },
        Side {
            area: Window::new(x + w, y, EDGE, h),
            offset: w,
            reverse: false,
        },
        Side {
            area: Window::new(x + EDGE, y + h, w, EDGE),
            offset: w + h,
            reverse: true,
        },
        Side {
            area: Window::new(x, y + EDGE, EDGE, h),
            offset: 2 * w + h,
            reverse: true,
        },
    ]
}

impl Side {
    /// Each dash covers eight pixels along the path and leaves four untouched.
    pub(super) fn overlay(self, pixels: &mut [[u8; 2]], phase: usize, ink: [u8; 2]) {
        let vertical = self.area.width == EDGE;
        let len = self.area.width.max(self.area.height);
        for i in 0..len {
            // Adding one period before subtracting the phase gives a nonnegative
            // distance. Increasing the phase moves the dashes away from the origin.
            if (self.offset + i + PERIOD - phase) % PERIOD >= DASH {
                continue;
            }
            // LCD rows always run left to right, then top to bottom. The lower
            // and left edges traverse the same memory in the opposite direction.
            let pos = if self.reverse { len - 1 - i } else { i };
            for depth in 0..EDGE {
                pixels[if vertical {
                    pos * EDGE + depth
                } else {
                    depth * len + pos
                }] = ink;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_move_clockwise_across_corners_and_leave_the_gaps_untouched() {
        const INK: [u8; 2] = [1, 2];
        for bounds in [Window::new(0, 0, 240, 240), Window::new(1, 20, 237, 51)] {
            let mut previous = Vec::new();
            for tick in (0..=48).step_by(4) {
                let mut rim = Vec::new();
                for side in sides(bounds) {
                    let mut strip = vec![[0, 0]; side.area.width * side.area.height];
                    side.overlay(&mut strip, phase(tick), INK);
                    let len = strip.len() / EDGE;
                    let mut run: Vec<_> = if side.area.width == EDGE {
                        strip
                            .as_chunks::<EDGE>()
                            .0
                            .iter()
                            .map(|r| {
                                assert_eq!(r, &[r[0]; EDGE]);
                                r[0]
                            })
                            .collect()
                    } else {
                        assert!(strip.chunks_exact(len).all(|row| row == &strip[..len]));
                        strip[..len].to_vec()
                    };
                    if side.reverse {
                        run.reverse();
                    }
                    rim.extend(run);
                }
                if previous.is_empty() {
                    assert!(rim.len().is_multiple_of(PERIOD));
                    assert!(
                        rim.as_chunks::<PERIOD>()
                            .0
                            .iter()
                            .all(|p| p[..DASH] == [INK; DASH]
                                && p[DASH..] == [[0, 0]; PERIOD - DASH])
                    );
                } else {
                    previous.rotate_right(1);
                    assert_eq!(rim, previous);
                }
                previous = rim;
            }
        }
    }
}
