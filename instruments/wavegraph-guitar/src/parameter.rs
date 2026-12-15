//! Stable control IDs, voice settings, and position scales for the guitar.
//! All program edits affect the next pick. CC1 is a separate live wheel.
use crate::{Bend, Params, Tone};
use wavegraph_core::parameter::Descriptor;

/// Signed bend depth in semitones.
pub const DEPTH: u16 = DESCRIPTORS[0].id;
/// Delay before bending, in ms.
pub const DELAY: u16 = DESCRIPTORS[1].id;
/// Outward travel in ms.
pub const RISE: u16 = DESCRIPTORS[2].id;
/// Dwell at full bend in ms.
pub const HOLD: u16 = DESCRIPTORS[3].id;
/// Travel back to the unbent pitch, in ms.
pub const RETURN: u16 = DESCRIPTORS[4].id;
/// Glass, nylon, or fretless bass string recipe.
pub const TONE: u16 = DESCRIPTORS[5].id;

/// Milliseconds per encoder click on the four bend timing controls.
pub const TIME_STEP_MS: u8 = 5;

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The nonnegative dial scale spans at most 1000 steps."
)]
fn nearest(v: f32) -> f32 {
    f32::from((v + 0.5) as u16)
}

pub(crate) fn depth(v: f32) -> f32 {
    // 24 semitone intervals across a 127-step dial. Round the unsigned
    // position first so both sides of the zero detent have equal width.
    nearest(v * 24. / 127.) - 12.
}

pub(crate) fn time(v: f32) -> f32 {
    // Delay and hold can vanish. Spread one second over 127 increments.
    nearest(v * 1000. / 127.)
}

pub(crate) fn ramp(v: f32) -> f32 {
    // Reserve the first millisecond for travel so the rise and return
    // ramps always have distinct endpoints. The remaining span is 999 ms.
    1. + nearest(v * 999. / 127.)
}

pub(crate) fn tone(v: f32) -> f32 {
    // Divide the 128 MIDI positions into three zones of 43, 42, and 43.
    if v < 42.5 {
        0.
    } else if v < 84.5 {
        1.
    } else {
        2.
    }
}

/// Native controls in dial order. A ramp always takes at least 1 ms.
pub const DESCRIPTORS: &[Descriptor] = &[
    Descriptor {
        unit: "st",
        min: -12.,
        max: 12.,
        from_midi: |v| depth(f32::from(v.min(127))),
        ..Descriptor::controller::<16>("depth", "DEPTH")
    },
    Descriptor {
        unit: "ms",
        max: 1000.,
        from_midi: |v| time(f32::from(v.min(127))),
        ..Descriptor::controller::<17>("delay", "DELAY")
    },
    Descriptor {
        unit: "ms",
        min: 1.,
        max: 1000.,
        from_midi: |v| ramp(f32::from(v.min(127))),
        ..Descriptor::controller::<18>("rise", "RISE")
    },
    Descriptor {
        unit: "ms",
        max: 1000.,
        from_midi: |v| time(f32::from(v.min(127))),
        ..Descriptor::controller::<19>("hold", "HOLD")
    },
    Descriptor {
        unit: "ms",
        min: 1.,
        max: 1000.,
        from_midi: |v| ramp(f32::from(v.min(127))),
        ..Descriptor::controller::<20>("return", "RETURN")
    },
    Descriptor {
        max: 2.,
        choices: &["glass", "nylon", "bass"],
        from_midi: |v| tone(f32::from(v)),
        ..Descriptor::controller::<74>("tone", "TONE")
    },
];

impl Bend {
    pub(crate) fn bounded(self) -> Self {
        Self {
            depth: self.depth.clamp(-12, 12),
            delay_ms: self.delay_ms.min(1000),
            rise_ms: self.rise_ms.clamp(1, 1000),
            hold_ms: self.hold_ms.min(1000),
            return_ms: self.return_ms.clamp(1, 1000),
        }
    }
}

impl Params {
    /// Apply a native edit, returning false without changing the program
    /// for an unknown ID, fraction, nonfinite value, or out-of-range edit.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Each descriptor checks its exact signed or unsigned integer domain."
    )]
    pub fn set(&mut self, id: u16, value: f32) -> bool {
        if !DESCRIPTORS.iter().any(|d| d.id == id && d.accepts(value)) {
            return false;
        }
        match id {
            DEPTH => self.bend.depth = value as i8,
            DELAY => self.bend.delay_ms = value as u16,
            RISE => self.bend.rise_ms = value as u16,
            HOLD => self.bend.hold_ms = value as u16,
            RETURN => self.bend.return_ms = value as u16,
            TONE => {
                self.tone = match value as u8 {
                    0 => Tone::Glass,
                    1 => Tone::Nylon,
                    _ => Tone::Bass,
                };
            }
            _ => return false,
        }
        true
    }

    /// Turn a bend encoder. Depth moves in semitones and timing in 5 ms
    /// increments. Clamp at the same endpoints as native program edits.
    pub fn turn(&mut self, id: u16, detents: i8) {
        let b = &mut self.bend;
        let time = match id {
            DEPTH => {
                b.depth = b.depth.saturating_add(detents).clamp(-12, 12);
                return;
            }
            DELAY => &mut b.delay_ms,
            RISE => &mut b.rise_ms,
            HOLD => &mut b.hold_ms,
            RETURN => &mut b.return_ms,
            _ => return,
        };
        let min = u16::from(matches!(id, RISE | RETURN));
        *time = time
            .saturating_add_signed(i16::from(detents).saturating_mul(i16::from(TIME_STEP_MS)))
            .clamp(min, 1000);
    }

    /// Read a control in its published units.
    #[must_use]
    pub fn native_value(self, id: u16) -> Option<f32> {
        Some(match id {
            DEPTH => f32::from(self.bend.depth),
            DELAY => f32::from(self.bend.delay_ms),
            RISE => f32::from(self.bend.rise_ms),
            HOLD => f32::from(self.bend.hold_ms),
            RETURN => f32::from(self.bend.return_ms),
            TONE => match self.tone {
                Tone::Glass => 0.,
                Tone::Nylon => 1.,
                Tone::Bass => 2.,
            },
            _ => return None,
        })
    }
}
