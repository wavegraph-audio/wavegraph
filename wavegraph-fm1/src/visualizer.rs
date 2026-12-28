//! Audio feedback at one cell per 4 × 4 pixels. Only the current and previous
//! intensities live in the strip. Expand to RGB565 directly in the caller's row.
#![forbid(unsafe_code)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Bounded 60-cell coordinates, 4-bit intensities and RGB565 channels."
)]

use crate::{
    capture::{Trace, WIDTH},
    overload::Severity,
    panel::Channel,
};

const SIDE: usize = 60;
const CELLS: usize = SIDE * SIDE;
const PERIOD: u32 = 4; // 100 Hz clock, 25 frames per second.
type Pixel = [u8; 2];
type Grid = [u8; CELLS];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Scene {
    Vortex,
    Ribbon,
    Orbit,
}

impl Scene {
    pub(super) fn next(current: Option<Self>) -> Self {
        match current {
            None | Some(Self::Orbit) => Self::Vortex,
            Some(Self::Vortex) => Self::Ribbon,
            Some(Self::Ribbon) => Self::Orbit,
        }
    }
}

/// Shared across the three scenes until reboot. Zero preserves the original
/// motion, decay, size and palette. Each side has sixteen encoder steps.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Tuning {
    pub(super) editing: bool,
    pub(super) amounts: [i8; 4],
}

impl Tuning {
    pub(super) const INITIAL: Self = Self {
        editing: false,
        amounts: [0; 4],
    };

    pub(super) fn turn(&mut self, deltas: [i8; 4]) {
        for (amount, delta) in self.amounts.iter_mut().zip(deltas) {
            *amount = amount.saturating_add(delta).clamp(-16, 16);
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct DisplayState {
    pub(super) tuning: Tuning,
    pub(super) badge: Option<Channel>,
    pub(super) lamps: (Option<Severity>, bool),
}

#[derive(Default)]
pub(super) struct Machine {
    owner: Option<Scene>,
    lit: bool,
    last: u32,
    phase_ticks: u32,
    display: DisplayState,
    legend: Option<u32>,
    decay: u8,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Step {
    Paint,
    Wait(u32),
    Sleep,
}

impl Machine {
    /// Another page may overwrite every byte of the strip.
    pub(super) fn reset(&mut self) {
        self.owner = None;
    }

    /// Coalesce early scope updates. Skip missed phases, never queue catch-up
    /// frames. The 512-frame palette and 240- and 256-step waves repeat in 7680.
    pub(super) fn advance(
        &mut self,
        surface: &mut Surface<'_>,
        trace: &Trace,
        now: u32,
        display: DisplayState,
    ) -> Step {
        let fresh = self.owner != Some(surface.scene);
        let elapsed = now.wrapping_sub(self.last);
        if !fresh && elapsed < PERIOD {
            return Step::Wait((PERIOD - elapsed) * 10);
        }
        let peak = trace.iter().map(|y| y.abs_diff(96)).max().unwrap_or(0);
        // Show the key only on entry into EDIT. Turning knobs must leave
        // the animation unobstructed. Expiry also repaints a sleeping scene.
        let legend = if !display.tuning.editing {
            None
        } else if !self.display.tuning.editing {
            Some(now)
        } else {
            self.legend.filter(|&start| now.wrapping_sub(start) < 100)
        };
        if !fresh && !self.lit && peak == 0 && self.display == display && self.legend == legend {
            return self.after_paint();
        }
        // Carry partial periods through late draws so the color and
        // rotation clocks stay in time even if every frame is a tick late.
        self.phase_ticks = if fresh {
            0
        } else {
            (self.phase_ticks + elapsed % (7680 * PERIOD)) % (7680 * PERIOD)
        };
        let phase = (self.phase_ticks / PERIOD).cast_signed();
        self.owner = Some(surface.scene);
        self.last = now;
        self.display = display;
        self.legend = legend;
        let [twist, trails, size, color] = display.tuning.amounts;
        if fresh || !self.lit {
            self.decay = 0;
            surface.grid.fill(0);
            self.lit = peak != 0;
        } else {
            // Q5 loss per painted frame, from 3 levels down to 1/2.
            // Carry fractions across warps. Even the longest trail fades.
            let loss = if trails < 0 {
                32 - 4 * i32::from(trails)
            } else {
                32 - i32::from(trails)
            };
            self.decay += loss as u8;
            let left = surface.warp(
                phase,
                i32::from(peak),
                16 + i32::from(twist),
                self.decay >> 5,
            );
            self.decay &= 31;
            self.lit = peak != 0 || left;
        }
        let p = if self.lit { phase } else { 0 };
        if peak != 0 || !self.lit {
            surface.stroke(trace, p, i32::from(peak), 32 + i32::from(size));
        }
        // Offset the 512-step palette without changing motion.
        let hue = (p + 15 * i32::from(color)).rem_euclid(512);
        surface.palette(hue as usize + [0, 112, 243][surface.scene as usize]);
        Step::Paint
    }

    pub(super) fn legend_visible(&self) -> bool {
        self.legend.is_some()
    }

    pub(super) fn after_paint(&self) -> Step {
        if self.lit
            || self.display.lamps.0.is_some()
            || self.legend_visible()
            || self.display.badge.is_some()
        {
            Step::Wait(PERIOD * 10)
        } else {
            Step::Sleep
        }
    }
}

pub(super) struct Surface<'a> {
    scene: Scene,
    grid: &'a mut Grid,
    colors: &'a mut [Pixel; 64],
}

fn tri(i: i32) -> i32 {
    64 - ((i & 255) - 128).abs()
}

// Q20 quarter sine, round(2^20 sin(i π/120)). Reflect the other quadrants.
// Products of two Q20 factors (radius below 96 cells) fit signed 64 bits.
const ONE: i64 = 1 << 20;
const SINE: [i32; 61] = [
    0, 27449, 54878, 82270, 109606, 136867, 164033, 191088, 218011, 244785, 271391, 297812, 324028,
    350022, 375776, 401273, 426494, 451424, 476044, 500337, 524288, 547879, 571095, 593920, 616338,
    638333, 659890, 680996, 701634, 721792, 741455, 760610, 779244, 797343, 814897, 831891, 848316,
    864159, 879410, 894058, 908093, 921507, 934288, 946429, 957922, 968758, 978930, 988431, 997255,
    1005395, 1012847, 1019604, 1025662, 1031017, 1035666, 1039605, 1042832, 1045344, 1047139,
    1048217, 1048576,
];
// Stop position in Q16, round(4 × 2^16 × min(i/59, 1)^0.86).
const RAMP: [u32; 64] = [
    0, 7863, 14272, 20227, 25905, 31385, 36713, 41917, 47018, 52030, 56965, 61831, 66635, 71384,
    76081, 80732, 85340, 89907, 94437, 98932, 103393, 107824, 112225, 116599, 120945, 125267,
    129564, 133838, 138090, 142321, 146532, 150723, 154895, 159048, 163185, 167304, 171407, 175493,
    179565, 183621, 187663, 191691, 195705, 199706, 203693, 207668, 211631, 215581, 219520, 223448,
    227364, 231269, 235164, 239048, 242921, 246785, 250639, 254483, 258318, 262144, 262144, 262144,
    262144, 262144,
];

fn sin(i: i32) -> i64 {
    let angle = i.rem_euclid(240);
    let q = angle % 120;
    let value = i64::from(SINE[q.min(120 - q) as usize]);
    if angle < 120 { value } else { -value }
}

fn project(r: i64, i: i32) -> i32 {
    ((r * sin(i) + (1 << 39)) >> 40) as i32
}

impl<'a> Surface<'a> {
    pub(super) fn new(scene: Scene, strip: &'a mut [Pixel; 8 * WIDTH]) -> Self {
        let (cells, palette) = strip.split_at_mut(CELLS / 2);
        Self {
            scene,
            grid: cells
                .as_flattened_mut()
                .first_chunk_mut()
                .expect("3600 bytes"),
            colors: palette.first_chunk_mut().expect("128 palette bytes"),
        }
    }

    /// Q8 source coordinates. Stop just short of 59 so even the bottom
    /// right interpolation neighbor is in range. Use four fractional bits.
    fn previous(&self, u: i32, v: i32, loss: u8) -> u8 {
        let u = u.clamp(0, 59 * 256 - 1) as usize;
        let v = v.clamp(0, 59 * 256 - 1) as usize;
        let j = (v >> 8) * SIDE + (u >> 8);
        let a = (u >> 4 & 15) as u16;
        let b = (v >> 4 & 15) as u16;
        let line = |k: usize| {
            u16::from(self.grid[k] >> 4) * (16 - a) + u16::from(self.grid[k + 1] >> 4) * a
        };
        let value = (line(j) * (16 - b) + line(j + SIDE) * b + 128) >> 8;
        (value as u8).saturating_sub(loss)
    }

    fn warp(&mut self, t: i32, peak: i32, motion: i32, loss: u8) -> bool {
        for v in &mut *self.grid {
            *v <<= 4;
        }
        // Motion is Q4, zero to double the normal rotation or shear.
        let zoom = tri(t * 2) >> 3;
        let spin = tri(t * 3) >> 1;
        let mut left = 0;
        for y in 0..60 {
            for x in 0..60 {
                let (u, v) = if self.scene == Scene::Ribbon {
                    (
                        x * 256 + ((tri(6 * y + t * 3) * motion) >> 2),
                        (y - 30) * (230 + zoom) + 30 * 256 + ((tri(x * 7 - t * 3) * motion) >> 2),
                    )
                } else {
                    let (scale, twist) = if self.scene == Scene::Vortex {
                        (
                            239 - (peak >> 3) + zoom,
                            spin + (tri(t * 2 + ((x * x + y * y) >> 4)) >> 1),
                        )
                    } else {
                        (226 - (peak >> 2), tri(2 * t) >> 2)
                    };
                    let twist = (twist * motion) >> 4;
                    let u = x * scale - y * twist;
                    let v = y * scale + x * twist;
                    // Rotate across the seam. The origin lies between pixels.
                    if u < 0 {
                        (v, -1 - u)
                    } else if v < 0 {
                        (-1 - v, u)
                    } else {
                        (u, v)
                    }
                };
                let value = self.previous(u, v, loss);
                self.grid[(60 * y + x) as usize] |= value;
                left |= value;
            }
        }
        left != 0
    }

    fn point(&mut self, x: i32, y: i32, value: u8) {
        let cell = &mut self.grid[(y.clamp(0, 59) * 60 + x.clamp(0, 59)) as usize];
        *cell = (*cell & 15).max(value);
    }

    fn stroke(&mut self, trace: &Trace, p: i32, peak: i32, size: i32) {
        let groups = trace.as_chunks::<4>().0;
        let mut px = 0;
        let mut py = 0;
        for i in 0..=60 {
            let k = if i < 60 {
                i
            } else if self.scene == Scene::Ribbon {
                59
            } else {
                0
            };
            // Signed amplitude in thirty-seconds of a cell, at most 384.
            let amp = 384
                - groups[k as usize]
                    .iter()
                    .map(|&a| i32::from(a))
                    .sum::<i32>();
            let (x, y) = if self.scene == Scene::Ribbon {
                let x = i.min(59);
                // Scale the excursion about 29.5 in Q5, from half to 1.5x.
                let offset = 14 * amp + 25 * tri(6 * i + 2 * p);
                let y = 30 + (size * offset).div_euclid(350 * 32);
                if peak != 0 {
                    self.point(x, 59 - y, 12);
                }
                (x, y)
            } else {
                let r = if peak == 0 {
                    i64::from(20 + (tri(13 * i) >> 4)) * ONE
                } else if self.scene == Scene::Vortex {
                    let offset = (tri(9 * i + p * 2) + tri(4 * i - p * 3)) >> 4;
                    (i64::from((19 + (peak >> 4) + offset) * 32 + amp) * (ONE / 32)).max(3 * ONE)
                } else {
                    // 0.245 peak + 0.53 amp/32 + 3.6 sin, in Q20.
                    12 * ONE
                        + i64::from(784 * peak + 53 * amp) * ONE / 3200
                        + 18 * sin(12 * i + p * 3) / 5
                };
                // The projected radius including the halo stays below 96 cells.
                let r = (r * i64::from(size)) >> 5;
                if i % 5 == 0 {
                    let pos = (i + p) % 60;
                    let dot = (r + 5 * ONE) / 4;
                    self.point(
                        project(dot, 60 - pos),
                        project(dot, pos),
                        if peak != 0 { 13 } else { 8 },
                    );
                }
                if self.scene == Scene::Orbit && peak != 0 {
                    let halo = r + 12 * ONE + 3 * sin(8 * i - 2 * p);
                    self.point(project(halo, 60 - i), project(halo, i), 10);
                }
                (project(r, 60 - i), project(r, i))
            };
            if i == 0 {
                px = x;
                py = y;
            }
            loop {
                self.point(px, py, if peak != 0 { 15 } else { 10 });
                if px == x && py == y {
                    break;
                }
                px += (x - px).signum();
                py += (y - py).signum();
            }
        }
    }

    fn palette(&mut self, p: usize) {
        const STOPS: [[u32; 5]; 4] = [
            [0x030517, 0x2b0b63, 0x293fe9, 0x00e8ff, 0xedffff],
            [0x090420, 0x4b086f, 0xc416b2, 0xff6857, 0xfff4b7],
            [0x000d1e, 0x002775, 0x007f96, 0x50f4af, 0xfaffdb],
            [0x08021e, 0x47137d, 0xdb1c73, 0xff9e1a, 0xfffae4],
        ];
        let index = (p >> 7) & 3;
        let mix = (p & 127) as u32;
        for (pixel, f) in self.colors.iter_mut().zip(RAMP) {
            let j = (f >> 16).min(3);
            let frac = f - (j << 16);
            let j = j as usize;
            // Crossfade two Q16 ramps in Q7, round once to eight bits.
            let channel = |shift: u32| {
                let ramp = |s: &[u32; 5]| {
                    ((s[j] >> shift) & 255) * (65536 - frac) + ((s[j + 1] >> shift) & 255) * frac
                };
                ((ramp(&STOPS[index]) * (128 - mix)
                    + ramp(&STOPS[(index + 1) & 3]) * mix
                    + (1 << 22))
                    >> 23) as u16
            };
            *pixel = ((channel(16) >> 3) << 11 | (channel(8) >> 2) << 5 | (channel(0) >> 3))
                .to_be_bytes();
        }
    }

    /// Interpolate vertically once per column. Each result is in quarters
    /// of a level (0..60), so horizontal interpolation needs only a shift.
    /// The first pixel repeats column zero and the last three clamp to 59.
    fn ribbon(&self, y: usize, row: &mut [Pixel]) {
        let y = y.saturating_sub(1);
        let rows = self.grid.as_chunks::<SIDE>().0;
        let upper = &rows[y >> 2];
        let lower = &rows[(y >> 2).saturating_add(1).min(SIDE - 1)];
        let fy = y & 3;
        let mut columns = upper
            .iter()
            .zip(lower)
            .map(|(&a, &b)| usize::from(a & 15) * (4 - fy) + usize::from(b & 15) * fy);
        let mut a = columns.next().expect("first column");
        row[0] = self.colors[a];
        let (groups, end) = row[1..].as_chunks_mut::<4>();
        for ([p, q, r, s], b) in groups.iter_mut().zip(columns) {
            *p = self.colors[a];
            *q = self.colors[(3 * a + b + 2) >> 2];
            *r = self.colors[(a + b + 1) >> 1];
            *s = self.colors[(a + 3 * b + 2) >> 2];
            a = b;
        }
        end.fill(self.colors[a]);
    }

    /// In a quarter turn both coordinates are even. One half-row walks
    /// the grid across, the other down. Each cell contributes a sample
    /// and the midpoint to its neighbor. Work from the rim inward to
    /// make the last two pixels on each rim share the clamped sample.
    fn radial(&self, y: usize, row: &mut [Pixel]) {
        let rows = self.grid.as_chunks::<SIDE>().0;
        let v = if y < 120 { 119 - y } else { y - 120 };
        let a = v >> 1;
        let b = (a + (v & 1)).min(SIDE - 1);
        let (left, right) = row.split_at_mut(120);
        let left = left.as_chunks_mut::<2>().0;
        let right = right.as_chunks_mut::<2>().0;
        let (upper, lower) = (&rows[a], &rows[b]);
        let mut previous_left = 0;
        let mut previous_right = 0;
        for (k, (l, r)) in left.iter_mut().zip(right.iter_mut().rev()).enumerate() {
            let column = SIDE - 1 - k;
            let line = &rows[column];
            // Q1 levels. Their sum is the Q2 index at a midpoint.
            let across = usize::from((upper[column] & 15) + (lower[column] & 15));
            let down = usize::from((line[a] & 15) + (line[b] & 15));
            let (i, j) = if y < 120 {
                (across, down)
            } else {
                (down, across)
            };
            *l = [self.colors[previous_left + i], self.colors[2 * i]];
            *r = [self.colors[2 * j], self.colors[previous_right + j]];
            previous_left = i;
            previous_right = j;
        }
        row[0] = row[1];
        row[239] = row[238];
    }

    pub(super) fn row(&self, y: usize, pixels: &mut [Pixel]) {
        if self.scene == Scene::Ribbon {
            self.ribbon(y, pixels);
        } else {
            self.radial(y, pixels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::FLAT;

    const SCENES: [Scene; 3] = [Scene::Vortex, Scene::Ribbon, Scene::Orbit];

    fn triangle(t: usize) -> Trace {
        core::array::from_fn(|x| {
            let j = (x + 3 * t) % 120;
            (36 + 2 * j.min(120 - j)) as u8
        })
    }

    fn crc(surface: &Surface<'_>) -> u32 {
        let mut crc = !0_u32;
        let mut row = [[0; 2]; WIDTH];
        for y in 0..WIDTH {
            surface.row(y, &mut row);
            for &byte in row.as_flattened() {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
                }
            }
        }
        !crc
    }

    #[test]
    fn reference_frames_and_decay() {
        let mut results = Vec::new();
        for scene in SCENES {
            let mut strip = [[0; 2]; 8 * WIDTH];
            let mut surface = Surface::new(scene, &mut strip);
            let mut m = Machine::default();
            for t in 0..32 {
                assert_eq!(
                    m.advance(
                        &mut surface,
                        &triangle(t),
                        4 * t as u32,
                        DisplayState::default()
                    ),
                    Step::Paint
                );
            }
            let sum = surface.grid.iter().map(|n| u32::from(n & 15)).sum::<u32>();
            let count = surface.grid.iter().filter(|&&n| n & 15 != 0).count();
            let frame = crc(&surface);
            let inactive = (32..=48)
                .find(|t| {
                    assert_eq!(
                        m.advance(&mut surface, &FLAT, 4 * t, DisplayState::default()),
                        Step::Paint
                    );
                    m.after_paint() == Step::Sleep
                })
                .expect("four-bit history decays");
            results.push((sum, count, frame, inactive));
            assert_eq!(
                m.advance(&mut surface, &FLAT, 200, DisplayState::default()),
                Step::Sleep
            );
        }
        assert_eq!(
            results,
            [
                (11900, 2229, 0xdec1_ac2d, 45),
                (11421, 2002, 0xde93_740b, 44),
                (12952, 2713, 0x5de9_6c8a, 41)
            ]
        );
    }

    #[test]
    fn high_nibbles_only_and_clamped_neighbors() {
        let mut strip = [[0xf0; 2]; 8 * WIDTH];
        let s = Surface::new(Scene::Vortex, &mut strip);
        for (x, y) in [(0, 0), (-4000, 800), (59 * 256, 59 * 256), (123, 345)] {
            assert_eq!(s.previous(x, y, 1), 14);
        }
        s.grid.fill(15);
        assert_eq!(s.previous(232, 17, 1), 0);
        s.grid[CELLS - 1] = 0xf0;
        assert_eq!(s.previous(i32::MAX, i32::MAX, 1), 12);
        s.colors[60] = [255, 255];
        s.grid.fill(15);
        let mut row = [[0; 2]; WIDTH];
        s.row(239, &mut row);
        assert_eq!(row, [[255; 2]; WIDTH]);
    }

    #[test]
    fn overlays_and_scene_changes_discard_the_entire_history() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        let mut m = Machine::default();
        for scene in SCENES {
            let mut s = Surface::new(scene, &mut strip);
            m.advance(&mut s, &triangle(0), 100, DisplayState::default());
            let first = crc(&s);
            m.advance(&mut s, &[191; WIDTH], 104, DisplayState::default());
            m.reset();
            strip.fill([255; 2]);
            let mut s = Surface::new(scene, &mut strip);
            m.advance(&mut s, &triangle(0), 105, DisplayState::default());
            assert_eq!(first, crc(&s));
            m.advance(&mut s, &[0; WIDTH], 109, DisplayState::default());
            assert_ne!(first, crc(&s));
        }
    }

    #[test]
    fn resting_motif_is_never_fed_back_into_the_first_note() {
        for scene in SCENES {
            let mut strip = [[0; 2]; 8 * WIDTH];
            let mut surface = Surface::new(scene, &mut strip);
            let mut m = Machine::default();
            m.advance(&mut surface, &FLAT, 0, DisplayState::default());
            assert!(surface.grid.iter().any(|&n| n != 0));
            let extreme = core::array::from_fn(|x| if x & 4 == 0 { 0 } else { 191 });
            assert_eq!(
                m.advance(&mut surface, &extreme, 4, DisplayState::default()),
                Step::Paint
            );
            let restarted = *surface.grid;
            surface.grid.fill(0);
            surface.stroke(&extreme, 1, 96, 32);
            assert_eq!(restarted, *surface.grid);
        }
    }

    #[test]
    fn scanout_matches_bilinear_samples_including_edges_and_seams() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        for scene in SCENES {
            let s = Surface::new(scene, &mut strip);
            for (i, cell) in s.grid.iter_mut().enumerate() {
                *cell = (i * 73 + i / SIDE) as u8;
            }
            for (i, color) in s.colors.iter_mut().enumerate() {
                *color = [i as u8; 2];
            }
            let sample = |x: usize, y: usize| {
                let at =
                    |a: usize, b: usize| usize::from(s.grid[a.min(59) + SIDE * b.min(59)] & 15);
                let (a, b) = (x / 4, y / 4);
                let (fx, fy) = (x % 4, y % 4);
                let line = |j| at(a, j) * (4 - fx) + at(a + 1, j) * fx;
                ((line(b) * (4 - fy) + line(b + 1) * fy + 2) / 4) as u8
            };
            for y in 0..WIDTH {
                let mut row = [[255; 2]; WIDTH];
                s.row(y, &mut row);
                for (x, pixel) in row.into_iter().enumerate() {
                    let radius = |p: usize| 2 * if p < 120 { 119 - p } else { p - 120 };
                    let expected = if scene == Scene::Ribbon {
                        sample(x.saturating_sub(1), y.saturating_sub(1))
                    } else if (x < 120) == (y < 120) {
                        sample(radius(x), radius(y))
                    } else {
                        sample(radius(y), radius(x))
                    };
                    assert_eq!(pixel, [expected; 2], "{scene:?} ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn edit_labels_and_channel_number_expire_over_a_resting_scene() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        let mut s = Surface::new(Scene::Orbit, &mut strip);
        let mut m = Machine::default();
        let mut state = DisplayState::default();
        let start = u32::MAX - 60;
        state.tuning.editing = true;
        assert_eq!(m.advance(&mut s, &FLAT, start, state), Step::Paint);
        assert!(m.legend_visible());
        let original = crc(&s);
        state.badge = Some(Channel::Two);
        assert_eq!(
            m.advance(&mut s, &FLAT, start.wrapping_add(20), state),
            Step::Paint
        );
        state.tuning.turn([1, 0, 0, 0]);
        assert_eq!(
            m.advance(&mut s, &FLAT, start.wrapping_add(96), state),
            Step::Paint
        );
        assert!(m.legend_visible());
        assert_eq!(
            m.advance(&mut s, &FLAT, start.wrapping_add(100), state),
            Step::Paint
        );
        assert!(!m.legend_visible());
        state.badge = None;
        assert_eq!(m.advance(&mut s, &FLAT, 45, state), Step::Paint);
        assert_eq!(m.after_paint(), Step::Sleep);
        assert_eq!(crc(&s), original);
        state.tuning.turn([0, 0, 1, 1]);
        assert_eq!(m.advance(&mut s, &FLAT, 50, state), Step::Paint);
        assert!(!m.legend_visible());
        assert_ne!(crc(&s), original);
        assert_eq!(m.after_paint(), Step::Sleep);
    }

    #[test]
    fn each_visual_knob_changes_every_scene_and_longest_trails_still_fade() {
        for scene in SCENES {
            let render = |turns| {
                let mut strip = [[0; 2]; 8 * WIDTH];
                let mut s = Surface::new(scene, &mut strip);
                let mut m = Machine::default();
                let mut state = DisplayState::default();
                state.tuning.turn(turns);
                for t in 0..12 {
                    m.advance(&mut s, &triangle(t), 4 * t as u32, state);
                }
                let frame = crc(&s);
                for t in 12..=43 {
                    m.advance(&mut s, &FLAT, 4 * t, state);
                }
                assert_eq!(m.after_paint(), Step::Sleep);
                frame
            };
            let original = render([0; 4]);
            for i in 0..4 {
                let mut turns = [0; 4];
                turns[i] = 8;
                assert_ne!(render(turns), original, "{scene:?} knob {i}");
            }
            for limit in [i8::MAX, i8::MIN] {
                assert_ne!(render([limit; 4]), original);
            }
        }
    }

    #[test]
    fn wrap_early_wakes_and_sleeping_lamps() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        let mut s = Surface::new(Scene::Ribbon, &mut strip);
        let mut m = Machine::default();
        let trace = triangle(1);
        assert_eq!(
            m.advance(&mut s, &trace, u32::MAX - 2, DisplayState::default()),
            Step::Paint
        );
        assert_eq!(
            m.advance(&mut s, &trace, 0, DisplayState::default()),
            Step::Wait(10)
        );
        assert_eq!(
            m.advance(&mut s, &trace, 1, DisplayState::default()),
            Step::Paint
        );
        assert_eq!(
            m.advance(&mut s, &trace, 14, DisplayState::default()),
            Step::Paint
        );
        assert_eq!(m.phase_ticks, 17);
        m.reset();
        assert_eq!(
            m.advance(&mut s, &FLAT, 15, DisplayState::default()),
            Step::Paint
        );
        assert_eq!(m.after_paint(), Step::Sleep);
        assert_eq!(
            m.advance(
                &mut s,
                &FLAT,
                19,
                DisplayState {
                    lamps: (Some(Severity::Red), true),
                    ..DisplayState::default()
                }
            ),
            Step::Paint
        );
        assert_eq!(m.after_paint(), Step::Wait(40));
        assert_eq!(
            m.advance(
                &mut s,
                &FLAT,
                23,
                DisplayState {
                    lamps: (None, true),
                    ..DisplayState::default()
                }
            ),
            Step::Paint
        );
        assert_eq!(m.after_paint(), Step::Sleep);
    }
}
