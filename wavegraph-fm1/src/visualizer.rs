//! Four audio visualizers share one intensity grid, clock, palette, and scanout.
//! The LCD strip holds two 4-bit generations of 60 × 60 cells. Expand a cell
//! to 4 × 4 pixels, or to 2 × 2 in a quadrant for rotational symmetry.
//! Fulcrum's [8K Reality](https://www.fulcrum-demo.org/2015/8k-reality/)
//! shared its rendering loop across scene-specific distance functions.
//! Here the generators write four-bit light levels. Only Feedback needs
//! to warp the previous frame. All four reuse the same RGB565 row writer.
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
    panel::{Channel, turn_index},
};

const SIDE: usize = 60;
const CELLS: usize = SIDE * SIDE;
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

/// ALGORITHM picks the generator. A long FX press steps through its three
/// variations, preserving the original Vortex, Ribbon and Orbit cycle.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) enum Mode {
    #[default]
    Feedback,
    Plasma,
    Tunnel,
    Terrain,
}

impl Mode {
    const ALL: [Self; 4] = [Self::Feedback, Self::Plasma, Self::Tunnel, Self::Terrain];

    /// The panel clock ticks every 10 ms. Feedback warps its history
    /// once per paint, so preserve its original 40 ms step. The other
    /// generators can draw a new field every 30 ms without a warp.
    fn period(self) -> u32 {
        match self {
            Self::Feedback => 4,
            Self::Plasma | Self::Tunnel | Self::Terrain => 3,
        }
    }

    pub(super) fn turn(self, detents: i8) -> Self {
        Self::ALL[usize::from(turn_index(self as u8, detents, Self::ALL.len()))]
    }

    pub(super) fn title(self, scene: Scene) -> &'static str {
        let titles = match self {
            Self::Feedback => ["VORTEX", "RIBBON", "ORBIT"],
            Self::Plasma => ["PLASMA 1", "PLASMA 2", "PLASMA 3"],
            Self::Tunnel => ["TUNNEL 1", "TUNNEL 2", "TUNNEL 3"],
            Self::Terrain => ["TERRAIN 1", "TERRAIN 2", "TERRAIN 3"],
        };
        titles[scene as usize]
    }
}

/// Shared until reboot. Zero preserves the original motion, decay, size
/// and palette. Each side has sixteen encoder steps.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Tuning {
    pub(super) editing: bool,
    pub(super) mode: Mode,
    pub(super) amounts: [i8; 4],
}

impl Tuning {
    pub(super) const INITIAL: Self = Self {
        editing: false,
        mode: Mode::Feedback,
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
    pub(super) playing: bool,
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
        let mode = display.tuning.mode;
        let period = mode.period();
        surface.mode = mode;
        let fresh = self.owner != Some(surface.scene) || self.display.tuning.mode != mode;
        let elapsed = now.wrapping_sub(self.last);
        if !fresh && elapsed < period {
            return Step::Wait((period - elapsed) * 10);
        }
        let peak = trace.iter().map(|y| y.abs_diff(96)).max().unwrap_or(0);
        // The focused voice often rests while the rest of the rack plays.
        // Feedback keeps moving by warping its trails. The other generators
        // must draw through rests or the picture freezes and jumps to phase
        // zero. After STOP, live input and the last trails still get a turn.
        let active = peak != 0 || (mode != Mode::Feedback && display.playing);
        // Name a new algorithm or variation briefly. K1-K4 leave the view
        // unobstructed. Expiry also repaints a sleeping scene.
        let legend = if !display.tuning.editing {
            None
        } else if fresh || !self.display.tuning.editing {
            Some(now)
        } else {
            self.legend.filter(|&start| now.wrapping_sub(start) < 100)
        };
        if !fresh && !self.lit && !active && self.display == display && self.legend == legend {
            return self.after_paint();
        }
        // Carry partial periods through late draws so the color and
        // rotation clocks stay in time even if every frame is a tick late.
        self.phase_ticks = if fresh {
            0
        } else {
            (self.phase_ticks + elapsed % (7680 * period)) % (7680 * period)
        };
        let phase = (self.phase_ticks / period).cast_signed();
        self.owner = Some(surface.scene);
        self.last = now;
        self.display = display;
        self.legend = legend;
        let [twist, trails, size, color] = display.tuning.amounts;
        let motion = 16 + i32::from(twist);
        let reset = fresh || !self.lit;
        if reset {
            self.decay = 0;
            surface.grid.fill(0);
            self.lit = active;
        } else {
            // Q5 loss per painted frame, from 3 levels down to 1/2.
            // Carry fractions across warps. Even the longest trail fades.
            let loss = if trails < 0 {
                32 - 4 * i32::from(trails)
            } else {
                32 - i32::from(trails)
            };
            self.decay += u8::try_from(loss).expect("Q5 loss in 16..=96");
            let loss = self.decay >> 5;
            let left = if mode == Mode::Feedback {
                surface.warp(phase, i32::from(peak), motion, loss)
            } else {
                // Dense fields need shorter exposures than single strokes.
                // Retain the fractional carry even on a zero-loss frame.
                let mut left = 0;
                for level in &mut *surface.grid {
                    *level = level.saturating_sub(3 * loss);
                    left |= *level;
                }
                left != 0
            };
            self.decay &= 31;
            self.lit = active || left;
        }
        let p = if self.lit { phase } else { 0 };
        if active || !self.lit {
            let size = 32 + i32::from(size);
            let peak = if mode == Mode::Feedback {
                i32::from(peak)
            } else {
                surface.follow(trace, peak, reset || !self.lit)
            };
            match mode {
                Mode::Feedback => surface.stroke(trace, p, peak, size),
                Mode::Plasma => surface.plasma(p, peak, motion, size),
                Mode::Tunnel => surface.tunnel(p, peak, motion, size),
                Mode::Terrain => surface.terrain(p, motion, size),
            }
        }
        // Offset the 512-step palette without changing motion.
        let hue = (p + 15 * i32::from(color)).rem_euclid(512);
        surface.palette(hue as usize + [0, 112, 243][surface.scene as usize] + 128 * mode as usize);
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
            Step::Wait(self.display.tuning.mode.period() * 10)
        } else {
            Step::Sleep
        }
    }
}

pub(super) struct Surface<'a> {
    scene: Scene,
    mode: Mode,
    grid: &'a mut Grid,
    colors: &'a mut [Pixel; 64],
    signal: &'a mut [u8; SIDE + 1],
}

fn tri(i: i32) -> i32 {
    64 - ((i & 255) - 128).abs()
}

// Round off the triangular wave's corners for a smooth 256-step oscillator.
// On a positive half-cycle let x = tri/64. The parabola 1 - (1 - x)^2
// reaches 1 with zero slope. Reflect the negative half and return Q6.
fn wave(i: i32) -> i32 {
    let a = tri(i);
    (a * (128 - a.abs())) >> 6
}

// Four consecutive scope samples share one cell. Subtract their sum from
// 4 × the resting row (96) to make upward deflection positive, within ±384.
fn amplitude(trace: &Trace, i: usize) -> i32 {
    384 - trace.as_chunks::<4>().0[i]
        .iter()
        .map(|&v| i32::from(v))
        .sum::<i32>()
}

// Q20 quarter sine, round(2^20 sin(i π/120)). Reflect the other quadrants.
// Feedback projects Q20 radii with a Q40 intermediate. Tunnel uses the
// same table at lower precision to keep its projection in 32 bits.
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
        let (cells, tail) = strip.split_at_mut(CELLS / 2);
        let (palette, spare) = tail.split_at_mut(64);
        Self {
            scene,
            mode: Mode::Feedback,
            grid: cells
                .as_flattened_mut()
                .first_chunk_mut()
                .expect("3600 bytes"),
            colors: palette.first_chunk_mut().expect("128 palette bytes"),
            signal: spare
                .as_flattened_mut()
                .first_chunk_mut()
                .expect("61 signal bytes"),
        }
    }

    /// Smooth the modulation only. The 112 unused bytes at the end of the
    /// LCD strip can hold one mean per four scope columns and the peak.
    /// Halve the distance to each new sample every frame, rounding toward
    /// the sample so a quiet voice settles exactly. Seed from the first
    /// trace whenever another page may have overwritten the strip.
    fn follow(&mut self, trace: &Trace, peak: u8, reset: bool) -> i32 {
        let update = |old: &mut u8, sample: u8| {
            *old = if reset {
                sample
            } else {
                let sum = u16::from(*old) + u16::from(sample);
                u8::try_from((sum + u16::from(sample > *old)) >> 1).expect("mean of two bytes")
            };
        };
        for (i, group) in trace.as_chunks::<4>().0.iter().enumerate() {
            let sum = group.iter().map(|&v| u16::from(v)).sum::<u16>();
            update(
                &mut self.signal[i],
                u8::try_from((sum + 2) >> 2).expect("mean of four bytes"),
            );
        }
        update(&mut self.signal[SIDE], peak);
        i32::from(self.signal[SIDE])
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

    /// Join consecutive trace samples with one step along each unfinished
    /// axis. Chebyshev distance to the endpoint falls by one on every step.
    fn line(&mut self, (mut x, mut y): (i32, i32), end: (i32, i32), level: u8) {
        loop {
            self.point(x, y, level);
            if (x, y) == end {
                break;
            }
            x += (end.0 - x).signum();
            y += (end.1 - y).signum();
        }
    }

    /// Cross-modulate waves like the kuva1 and kuva2 tables in Future Crew's
    /// [Second Reality](https://github.com/mtuomi/SecondReality/blob/master/PLZPART/PLZFILL.C#L59-L65).
    /// Generate the field directly and bend each row with its audio amplitude.
    fn plasma(&mut self, p: i32, peak: i32, motion: i32, size: i32) {
        // At the centre setting each cell advances 8 of 256 phase units,
        // giving 32 cells per cycle. Keep the step in quarters so each
        // size detent changes the spacing, from 12 down to 4 units/cell.
        let rate = 64 - size;
        for (y, row) in self.grid.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
            let bend = (96 - i32::from(self.signal[y])) >> 2;
            let v = ((i32::try_from(y).expect("row below 60") - 30) * rate) >> 2;
            let offset = p * 3 + bend + ((wave(v + 2 * p) * motion) >> 4);
            for (x, level) in row.iter_mut().enumerate() {
                let u = ((i32::try_from(x).expect("column below 60") - 30) * rate) >> 2;
                // The third oscillator follows a diagonal, a shear or
                // equal squared radii. The latter needs no square root.
                let ripple = match self.scene {
                    Scene::Vortex => u + v,
                    Scene::Ribbon => v - (u >> 1),
                    Scene::Orbit => (u * u + v * v) >> 7,
                };
                // Fold the three phases into bright, narrow isocontours.
                // A peak shifts their phase without moving the palette.
                let field = wave(u + offset)
                    + wave(v - 2 * p + wave(u - p))
                    + wave(ripple - p + (peak >> 2));
                // A triangular fold gives each palette band equal width.
                // Reserve 16 of its 128 steps for the dark valleys.
                let light = (tri(2 * field + p) + 48).max(0) >> 3;
                *level = (*level).max(u8::try_from(light).expect("four-bit contour"));
            }
        }
    }

    /// Project a chain of rings as in Second Reality's
    /// [dot tunnel](https://github.com/mtuomi/SecondReality/blob/master/TUNNELI/TUN10.PAS#L147-L168).
    /// Advance at a constant speed in depth so nearby dots accelerate
    /// past the listener in screen space.
    fn tunnel(&mut self, p: i32, peak: i32, motion: i32, size: i32) {
        // Pinhole projection gives r = focal_length × world_radius / z.
        // In depth units spaced eight apart, size 32 gives r = 32 cells
        // at z = 10. Wrap by one ring spacing every eight frames.
        for ring in 0..14 {
            let z = 8 * i32::from(ring) + 12 - (p & 7);
            let radius = (10 * size + peak) * 256 / z;
            // Oscillate the centre along a continuous path through depth.
            // Change its curvature, twist and dot count with the variation.
            let step = [8, 12, 6][self.scene as usize];
            // Keep four fractional bits until the last step. A whole
            // intensity cell would move a dot four LCD pixels at a time.
            let x = 30 * 16 + ((wave(2 * p + z) * motion) >> 3);
            let y = 30 * 16 + ((wave(p + z * (step - 5)) * motion) >> 3);
            let spin = p + ((z * motion) >> 4);
            // A turn is 240 units. Steps of 8, 12 and 6 place exactly
            // 30, 20 and 40 evenly spaced dots on each ring.
            for angle in (0..240).step_by(usize::try_from(step).expect("positive spacing")) {
                // A mean deflection of 96 adds 96/512 = 3/16 to the
                // radius. Even the nearest ring stays below 140 cells.
                let index = usize::try_from(angle / 4).expect("nonnegative angle");
                let a = 96 - i32::from(self.signal[index]);
                let r = (radius * (512 + a)) >> 9;

                // Q8 radius times Q12 sine fits in 28 magnitude bits.
                // Round the Q20 product back to sixteenths of a cell.
                let offset = |angle| {
                    let s = i32::try_from(sin(angle) >> 8).expect("Q12 sine");
                    (r * s + (1 << 15)) >> 16
                };
                let angle = angle + spin;
                self.dot(x + offset(60 - angle), y + offset(angle), 15 - ring);
            }
        }
    }

    /// Blend a moving dot across its four neighbors. Each axis contributes
    /// a Q4 weight, so a bilinear weight of one is 256. At a cell corner
    /// each neighbor would get only 1/4 of the light. Use 1 - (1 - w)^2
    /// to keep the dot visible there while preserving zero and full scale.
    fn dot(&mut self, x: i32, y: i32, level: u8) {
        let (u, v) = (x >> 4, y >> 4);
        let (fx, fy) = (x & 15, y & 15);
        for (row, wy) in [(v, 16 - fy), (v + 1, fy)] {
            for (col, wx) in [(u, 16 - fx), (u + 1, fx)] {
                if (0..60).contains(&col) && (0..60).contains(&row) {
                    let w = wx * wy;
                    let light = (i32::from(level) * w * (512 - w) + 32768) >> 16;
                    self.point(col, row, u8::try_from(light).expect("four-bit light"));
                }
            }
        }
    }

    /// Stack waveform contours from the horizon toward the viewer. Equal
    /// increments of depth would crowd the distant rows, so use a quadratic
    /// spacing approximation and increase the height of nearer ridges.
    fn terrain(&mut self, p: i32, motion: i32, size: i32) {
        for ridge in 0..10 {
            // A new ridge crosses the horizon every 16 frames. Squaring
            // distance in sixteenths spreads the front row to y ≈ 60.
            let d = 16 * i32::from(ridge) + (p & 15);
            let base = 12 + ((d * d) >> 9);
            let mut prev = None;
            for i in 0..60 {
                let x: i32 = i - 30;
                // Move the trace sideways one cell per four depth units.
                let column = usize::try_from(i + (d >> 2)).expect("nonnegative distance");
                let sample = 4 * (96 - i32::from(self.signal[column % SIDE]));
                // A moving folded wave gives the skyline a shape even
                // between notes. Pin the edges, split it, or lean it.
                let weight = match self.scene {
                    Scene::Vortex => 32 - x.abs(),
                    Scene::Ribbon => 32 - (2 * x.abs() - 30).abs(),
                    Scene::Orbit => 32 + (x >> 1),
                };
                let crest = wave(6 * x + d + p * 2) + wave(11 * x - d + p);
                let h = (sample + ((motion * crest) >> 3)).abs();
                // At the centre, a height of 384 and size 32 lift the
                // nearest ridge by 12 cells. Fade and flatten with depth.
                let height = (h * weight * size * (96 + d)) >> 23;
                let point = (i, base - height);
                self.line(prev.unwrap_or(point), point, 6 + ridge);
                prev = Some(point);
            }
        }
    }

    fn stroke(&mut self, trace: &Trace, p: i32, peak: i32, size: i32) {
        let mut prev = None;
        for i in 0..=60 {
            let k = if i < 60 {
                i
            } else if self.scene == Scene::Ribbon {
                59
            } else {
                0
            };
            // Signed amplitude in thirty-seconds of a cell, at most 384.
            let amp = amplitude(trace, k as usize);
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
            self.line(
                prev.unwrap_or((x, y)),
                (x, y),
                if peak != 0 { 15 } else { 10 },
            );
            prev = Some((x, y));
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
        if self.mode != Mode::Feedback || self.scene == Scene::Ribbon {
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
    fn every_mode_owns_its_first_frame_and_responds_to_the_trace() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        let mut machine = Machine::default();
        let mut state = DisplayState::default();
        state.tuning.editing = true;
        let mut titles = Vec::new();
        let mut frames = Vec::new();
        for scene in SCENES {
            for mode in Mode::ALL {
                let title = mode.title(scene);
                assert!(!titles.contains(&title));
                titles.push(title);
                state.tuning.mode = mode;
                // Same tick, same peak, different waveforms. Stale trails
                // from the preceding field must not survive a switch.
                let mut surface = Surface::new(scene, &mut strip);
                assert_eq!(
                    machine.advance(&mut surface, &triangle(0), 0, state),
                    Step::Paint
                );
                assert!(machine.legend_visible());
                let frame = crc(&surface);
                assert!(!frames.contains(&frame), "{title}");
                frames.push(frame);
                let mut clean = [[0; 2]; 8 * WIDTH];
                let mut reference = Surface::new(scene, &mut clean);
                Machine::default().advance(&mut reference, &triangle(0), 0, state);
                assert_eq!(surface.grid, reference.grid, "{title}");
                Machine::default().advance(&mut reference, &triangle(7), 0, state);
                assert_ne!(surface.grid, reference.grid, "{title}");
            }
        }
    }

    #[test]
    fn a_rest_in_the_focused_part_keeps_the_picture_moving_until_stop() {
        for mode in [Mode::Plasma, Mode::Tunnel, Mode::Terrain] {
            for scene in SCENES {
                let mut strip = [[0xff; 2]; 8 * WIDTH];
                let mut machine = Machine::default();
                let mut state = DisplayState {
                    playing: true,
                    ..DisplayState::default()
                };
                state.tuning.mode = mode;
                let mut previous = [0; CELLS];
                let start = u32::MAX - 10;
                for frame in 0..24 {
                    // Reborrow the strip exactly as Screen::visual does.
                    // Enter on silence, play one note, then rest for 600 ms.
                    let mut surface = Surface::new(scene, &mut strip);
                    let now = start.wrapping_add(frame * 3);
                    let trace = if frame == 3 { triangle(1) } else { FLAT };
                    assert_eq!(
                        machine.advance(&mut surface, &trace, now, state),
                        Step::Paint
                    );
                    assert_ne!(*surface.grid, previous, "{mode:?} {scene:?} frame {frame}");
                    previous = *surface.grid;
                    assert_eq!(machine.after_paint(), Step::Wait(30));
                    assert_eq!(
                        machine.advance(&mut surface, &trace, now.wrapping_add(2), state),
                        Step::Wait(10)
                    );
                }
                state.playing = false;
                let mut surface = Surface::new(scene, &mut strip);
                for frame in 24..36 {
                    machine.advance(&mut surface, &FLAT, start.wrapping_add(frame * 3), state);
                }
                assert_eq!(machine.after_paint(), Step::Sleep);
                state.playing = true;
                assert_eq!(
                    machine.advance(&mut surface, &FLAT, 110, state),
                    Step::Paint
                );
                assert_eq!(machine.after_paint(), Step::Wait(30));
            }
        }
    }

    #[test]
    fn tunnel_dots_move_between_cells_and_clip_at_the_rim() {
        let mut strip = [[0; 2]; 8 * WIDTH];
        let mut s = Surface::new(Scene::Vortex, &mut strip);
        // Advance one LCD pixel per step. A four-pixel jump leaves no
        // intermediate light in the neighboring cell.
        for x in (0..=16).step_by(4) {
            s.grid.fill(0);
            s.dot(x, 0, 15);
            if x == 0 {
                assert_eq!(s.grid[..2], [15, 0]);
            } else if x == 16 {
                assert_eq!(s.grid[..2], [0, 15]);
            } else {
                assert!(s.grid[..2].iter().all(|v| (1..15).contains(v)));
            }
        }
        s.grid.fill(0);
        s.dot(-16, 0, 15);
        s.dot(60 * 16, 0, 15);
        assert_eq!(*s.grid, [0; CELLS]);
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
        for (scene, mode) in SCENES.into_iter().flat_map(|s| Mode::ALL.map(|m| (s, m))) {
            let render = |turns| {
                let mut strip = [[0; 2]; 8 * WIDTH];
                let mut s = Surface::new(scene, &mut strip);
                let mut m = Machine::default();
                let mut state = DisplayState::default();
                state.tuning.mode = mode;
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
                assert_ne!(render(turns), original, "{mode:?} {scene:?} knob {i}");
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
