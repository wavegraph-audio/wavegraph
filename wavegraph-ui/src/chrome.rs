//! Turned metal knobs for small raster panels.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Local radii are at most 36, direction components at most 256, and detents fit a byte"
)]
use crate::Point;

/// A 73 x 73 rotary control with a silver cap, ticks, and a 270-degree track.
/// The scale and pointer use packed 0xRRGGBB colors. The host supplies the
/// background, label, value, and gesture binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChromeKnob {
    /// Center of the knob in target pixels.
    pub center: Point,
    /// Printed scale and index on the cap.
    pub ink: u32,
    /// Color of the filled arc.
    pub accent: u32,
    /// Unfilled portion of the arc.
    pub track: u32,
}

// Unit vectors scaled by 256 every 15 degrees from lower left through
// noon to lower right. One table drives the ticks, arc, and index.
const SCALE: [(i32, i32); 19] = [
    (-181, 181),
    (-222, 128),
    (-247, 66),
    (-256, 0),
    (-247, -66),
    (-222, -128),
    (-181, -181),
    (-128, -222),
    (-66, -247),
    (0, -256),
    (66, -247),
    (128, -222),
    (181, -181),
    (222, -128),
    (247, -66),
    (256, 0),
    (247, 66),
    (222, 128),
    (181, 181),
];

fn direction(value: u8, max: u8) -> (i32, i32) {
    // Linear interpolation across one short chord keeps the index within
    // a quarter pixel of the arc, including non-MIDI scales such as 0..200.
    let position = u16::from(value.min(max)) * 18;
    let steps = u16::from(max.max(1));
    let i = usize::from(position / steps);
    let f = i32::from(position % steps);
    let mix = |a, b| a + (b - a) * f / i32::from(steps);
    let (x, y) = SCALE[i];
    let (u, v) = SCALE[(i + 1).min(18)];
    (mix(x, u), mix(y, v))
}

impl ChromeKnob {
    /// Emit opaque pixels in 0xRRGGBB. Out-of-range settings clamp to
    /// the last detent. A zero maximum leaves the knob at its first stop.
    /// Repainting at another value overwrites the old pointer and arc.
    pub fn draw(self, value: u8, max: u8, mut pixel: impl FnMut(Point, u32)) {
        let (dx, dy) = direction(value, max);
        let mut put = |x, y, color| {
            pixel(
                Point::new(
                    self.center.x.saturating_add(x),
                    self.center.y.saturating_add(y),
                ),
                color,
            );
        };
        for (tx, ty) in SCALE {
            for r in 33..=36 {
                let x = (r * tx + 128) >> 8;
                let y = (r * ty + 128) >> 8;
                put(x, y, self.ink);
                if tx == 0 {
                    put(x + 1, y, self.ink);
                }
            }
        }
        for y in -31_i32..=31 {
            for x in -31_i32..=31 {
                let r2 = x * x + y * y;
                let color = if (27 * 27..=31 * 31).contains(&r2) && y <= x.abs() {
                    // Split at noon. Each half spans less than 180 degrees,
                    // so the cross product orders points within that half.
                    let filled = if (x < 0) == (dx < 0) {
                        dx * y <= dy * x
                    } else {
                        x < 0
                    };
                    if filled && value.min(max) != 0 {
                        self.accent
                    } else {
                        self.track
                    }
                } else if r2 <= 23 * 23 {
                    let along = dx * x + dy * y;
                    let across = dx * y - dy * x;
                    if (6 * 256..=21 * 256).contains(&along) && across.abs() < 420 {
                        self.ink
                    } else {
                        silver(x, y, r2)
                    }
                } else if x * x + (y - 3) * (y - 3) <= 24 * 24 {
                    if (x + y) & 1 == 0 { 0x7F8188 } else { 0xA6A7AB }
                } else {
                    continue;
                };
                put(x, y, color);
            }
        }
    }
}

fn silver(x: i32, y: i32, r2: i32) -> u32 {
    if r2 > 22 * 22 {
        return if x + y < 0 { 0xFFFFFF } else { 0x686D78 };
    }
    if r2 > 20 * 20 {
        return if (x - y) & 1 == 0 { 0xA7A9AE } else { 0xF8F8F6 };
    }
    if r2 > 19 * 19 {
        return 0xFDFDFF;
    }
    // Opposed reflections on a lathed surface. The ratio depends on angle
    // alone because both the numerator and denominator scale as radius squared.
    let shine = 96 * (x * x - y * y).abs() / r2.max(1);
    let level = 142 + shine - (x + y) / 3 + (r2 % 7);
    let gray = u32::try_from(level).unwrap_or_default();
    gray * 0x010101 + 0x000104
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detents_reach_both_stops_and_cross_noon() {
        assert_eq!(direction(0, 0), SCALE[0]);
        assert_eq!(direction(255, 200), SCALE[18]);
        assert_eq!(direction(12, 24), SCALE[9]);
        let mut prev = SCALE[0];
        for value in 1..=200 {
            let (x, y) = direction(value, 200);
            assert!(prev.0 * y > prev.1 * x);
            prev = (x, y);
        }
    }

    #[test]
    fn moving_the_pointer_erases_its_previous_position() {
        let knob = ChromeKnob {
            center: Point::new(36, 36),
            ink: 1,
            accent: 2,
            track: 3,
        };
        let render = |image: &mut [u32; 73 * 73], value| {
            knob.draw(value, 200, |p, c| {
                assert!((0..73).contains(&p.x) && (0..73).contains(&p.y));
                image[usize::try_from(p.x + 73 * p.y).expect("inside")] = c;
            })
        };
        let mut previous = [0; 73 * 73];
        render(&mut previous, 200);
        render(&mut previous, 100);
        let mut fresh = [0; 73 * 73];
        render(&mut fresh, 100);
        assert_eq!(previous, fresh);
        assert_eq!(fresh[36 + 73 * 25], knob.ink);
        assert_eq!(fresh[7 + 73 * 36], knob.accent);
        assert_eq!(fresh[65 + 73 * 36], knob.track);
    }
}
