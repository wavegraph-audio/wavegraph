//! Drawing and hit testing the desktop 303 rack.
//!
//! Choose a [`Layout`], then call [`Layout::dial`] with the rack origin and
//! an index in [`DIALS`]. Both layouts retain the six original front-panel
//! knobs and the smaller Overdrive knob. In the expanded rack, Overdrive
//! sits beside the stock dials. Folding the rack puts all seven on one row.
//!
//! Each [`RackDial`] carries its parameter, label, and center in logical
//! pixels. The host transforms the faceplate to the screen for drawing and
//! maps a pointer through the inverse transform for [`RackDial::contains`].
//! The half-open hit rectangle includes its left and top edges. A host can
//! cache [`RackDial::paint_body`], then use [`RackDial::paint_pointer`] for
//! the current value. The [filter-dial scale](super::dial::position) also
//! supplies the drag's starting position.

use crate::{Parameter, Program};
mod artwork;
pub use artwork::DialArt;

/// Continuous travel in 0..=127 for the retained program. The four filter
/// controls start exactly where a pointer drag would pick them up. Other
/// controls follow the native sweep before rounding for MIDI readback.
#[must_use]
pub fn position(program: &Program, parameter: Parameter) -> f32 {
    super::dial::position(program.message(parameter))
        .unwrap_or_else(|| program.controller_position(parameter))
}

/// The large stock dials and the smaller overdrive control, in rack order.
pub const DIALS: [(&str, Parameter); 7] = [
    ("Tune", Parameter::Tuning),
    ("Cutoff", Parameter::Cutoff),
    ("Resonance", Parameter::Resonance),
    ("Env Mod", Parameter::EnvMod),
    ("Decay", Parameter::Decay),
    ("Accent", Parameter::Accent),
    ("OVERDRIVE", Parameter::Overdrive),
];

/// The expanded face and its folded strip use different spacings.
#[derive(Clone, Copy, Debug)]
pub enum Layout {
    /// All six stock dials above the keyboard, with overdrive beside them.
    Expanded {
        /// Compression from normal spacing (0) to the compact editor (1).
        compact: f32,
    },
    /// All seven dials sit on one row.
    Folded,
}

impl Layout {
    /// Place a named control relative to the origin of the authored rack row.
    #[must_use]
    pub fn dial(self, origin: (f32, f32), index: usize) -> Option<RackDial> {
        let &(label, parameter) = DIALS.get(index)?;
        let slot = f32::from(u8::try_from(index).ok()?);
        let (x, y) = match self {
            Self::Folded => (242.0 + 70.0 * slot, 23.0),
            Self::Expanded { compact } if parameter == Parameter::Overdrive => {
                (172.0, 41.0 - 2.0 * compact.clamp(0.0, 1.0))
            }
            Self::Expanded { .. } => (242.0 + 81.0 * slot, 25.0),
        };
        Some(RackDial {
            parameter,
            label,
            center: (origin.0 + x, origin.1 + y),
        })
    }
}

/// Geometry and semantic binding of one rack control.
#[derive(Clone, Copy, Debug)]
pub struct RackDial {
    /// Instrument parameter controlled here.
    pub parameter: Parameter,
    /// Printed legend.
    pub label: &'static str,
    /// Center of the dial in logical pixels.
    pub center: (f32, f32),
}

impl RackDial {
    fn scale(self) -> u8 {
        if self.parameter == Parameter::Overdrive {
            1
        } else {
            2
        }
    }

    /// Half-open hit area of the control in the same logical pixels as its center.
    #[must_use]
    pub fn contains(self, x: f32, y: f32) -> bool {
        let (cx, cy) = self.center;
        let (w, top, bottom) = if self.scale() == 1 {
            (14.0, 14.0, 14.0)
        } else {
            (22.0, 20.0, 23.0)
        };
        (cx - w..cx + w).contains(&x) && (cy - top..cy + bottom).contains(&y)
    }

    /// Centered legend's top edge and font size in logical pixels.
    #[must_use]
    pub fn legend(self) -> (f32, f32) {
        if self.scale() == 1 {
            (self.center.1 + 12.0, 10.0)
        } else {
            (self.center.1 + 23.0, 11.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_positions_retain_fractional_edits_on_both_rows() {
        let program = Program {
            resonance: 0.5,
            attack_seconds: 0.0015,
            ..Program::default()
        };
        assert_eq!(position(&program, Parameter::Resonance), 63.5);
        assert!((position(&program, Parameter::Attack) - 3.175).abs() < 0.0001);
        assert_eq!(program.midi_value(Parameter::Resonance), 64);
        assert_eq!(program.midi_value(Parameter::Attack), 3);
    }
}
