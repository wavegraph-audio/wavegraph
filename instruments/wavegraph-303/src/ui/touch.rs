//! The 480 by 320 touch panel and its four banked encoders.
//!
//! [`cells`] places the six original dials above Attack, Overdrive, and
//! Muffler. The waveform switch sits above the stock dials. The bottom
//! right is reserved for the scope. Encoder banks span physical rows.
//! Coordinates include the 32-pixel status strip. Painting and [`hit`]
//! share the same half-open rectangles so a touch on a boundary selects
//! a single cell. Each [`Cell`] gives the control's printed label and
//! zero-based encoder number.
//!
//! | Bank | Encoder bindings, left to right |
//! | --- | --- |
//! | 0 | Cutoff, Resonance, Env Mod, Decay |
//! | 1 | Tuning, Attack, Accent, Overdrive |
//! | 2 | Waveform, Muffler |
//!
//! A tap on a control selects its [`bank`]. Within a switch tile,
//! [`switch_value`] also reports which printed stop was touched. Each stop
//! carries the seven-bit value accepted by [`Parameter::message`]. When a
//! numbered encoder turns, [`parameter`] identifies the bound control and
//! [`turn`] starts from its current native setting. [`readout`] formats
//! that setting in panel units without quantizing what the voice receives.
//!
//! ```rust
//! use wavegraph_303::{Message, ui::touch};
//!
//! let attack = Message::AttackSeconds(0.0015);
//! assert_eq!(touch::readout(attack), Some((1500, "US")));
//! assert_eq!(touch::turn(attack, 1), Some(Message::AttackSeconds(0.002)));
//! ```
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The authored cells lie within a fixed 480 by 320 pixel display."
)]

use super::encoder::Knob;
use crate::{Message, Muffler, Parameter, Waveform};
use wavegraph_ui::{Dial, DialColors, Point, Rect, dial_pointer};

/// Numbered encoder's parameter in a bank. The switch bank uses encoders 1 and 2.
#[must_use]
pub fn parameter(bank: u8, encoder: usize) -> Option<Parameter> {
    match bank {
        0 => Knob::direct().get(encoder).map(|k| k.parameter()),
        1 => [Knob::Tuning, Knob::Attack, Knob::Accent, Knob::Overdrive]
            .get(encoder)
            .map(|k| k.parameter()),
        2 => [Parameter::Waveform, Parameter::Muffler]
            .get(encoder)
            .copied(),
        _ => None,
    }
}

/// Encoder bank containing a parameter.
#[must_use]
pub const fn bank(parameter: Parameter) -> u8 {
    match parameter {
        Parameter::Cutoff | Parameter::Resonance | Parameter::EnvMod | Parameter::Decay => 0,
        Parameter::Tuning | Parameter::Attack | Parameter::Accent | Parameter::Overdrive => 1,
        Parameter::Waveform | Parameter::Muffler => 2,
    }
}

/// One touch target, with the matching panel artwork and encoder assignment.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// Control bound here.
    pub parameter: Parameter,
    /// Half-open screen rectangle.
    pub bounds: Rect,
    /// Zero-based index of the physical encoder when its row is selected.
    pub encoder: u8,
}

impl Cell {
    /// Printed name of the control.
    #[must_use]
    #[allow(
        clippy::missing_panics_doc,
        reason = "The eight remaining parameters have instrument-defined ASCII knob names."
    )]
    pub fn label(self) -> &'static str {
        match self.parameter {
            Parameter::EnvMod => "ENV MOD",
            Parameter::Waveform => "WAVE",
            Parameter::Muffler => "MUFFLER",
            p => {
                let knob = Knob::from_cc(p.cc()).expect("the other controls are knobs");
                core::str::from_utf8(knob.name())
                    .expect("ASCII panel legend")
                    .trim_end()
            }
        }
    }

    /// Position a shared 303 dial in its tile at twice the FM-1 cap diameter.
    #[must_use]
    pub fn dial<C>(self, value: u8, colors: DialColors<C>) -> Dial<C> {
        let origin = self.bounds.origin;
        let y = match self.parameter {
            Parameter::Attack | Parameter::Overdrive => 54,
            _ => 47,
        };
        Dial {
            center: Point::new(self.bounds.center().x, origin.y + y),
            scale: 2,
            pointer: dial_pointer(value, 127),
            colors,
        }
    }

    /// The printed stops of a switch, their MIDI positions, and touch areas.
    /// A rotary control has no stops.
    pub fn stops(self) -> impl Iterator<Item = (&'static str, u8, Rect)> {
        // Both the printed symbol and its half of the slider are tappable.
        // Leave the switch name outside the stops for bank selection.
        let stops: &[(&str, u8)] = match self.parameter {
            Parameter::Waveform => &[("SAW", 0), ("SQR", 127)],
            Parameter::Muffler => &[("OFF", 0), ("I", 64), ("II", 127)],
            _ => &[],
        };
        let (left, top, width, height) = match self.parameter {
            Parameter::Waveform => (54, 0, 75_u8, 38),
            _ => (1, 27, 26, 62),
        };
        (0u8..)
            .zip(stops.iter().copied())
            .map(move |(i, (label, value))| {
                let bounds = Rect {
                    origin: Point::new(
                        self.bounds.origin.x + left + i32::from(i) * i32::from(width),
                        self.bounds.origin.y + top,
                    ),
                    width: u32::from(width),
                    height,
                };
                (label, value, bounds)
            })
    }
}

/// Enumerate the ten painted controls, in encoder-bank order.
pub fn cells() -> impl Iterator<Item = Cell> {
    (0..3).flat_map(|row| {
        (0u8..4).filter_map(move |encoder| {
            let parameter = parameter(row, usize::from(encoder))?;
            let (x, y, width, height) = match parameter {
                Parameter::Waveform => (268, 32, 212, 38),
                Parameter::Attack => (0, 168, 80, 114),
                Parameter::Overdrive => (80, 168, 80, 114),
                Parameter::Muffler => (160, 168, 80, 114),
                p => {
                    let x = match p {
                        Parameter::Tuning => 0,
                        Parameter::Accent => 400,
                        _ => 80 + 80 * i32::from(encoder),
                    };
                    (x, 70, 80, 96)
                }
            };
            Some(Cell {
                parameter,
                bounds: Rect {
                    origin: Point::new(x, y),
                    width,
                    height,
                },
                encoder,
            })
        })
    })
}

/// Look up the control under a touch in native screen coordinates.
#[must_use]
pub fn hit(x: i32, y: i32) -> Option<Parameter> {
    cells()
        .find(|cell| contains(cell.bounds, x, y))
        .map(|cell| cell.parameter)
}

/// A tap on the legend selects a bank. A tap directly on a printed switch
/// position also sets that position, including when already selected.
#[must_use]
pub fn switch_value(x: i32, y: i32) -> Option<(Parameter, u8)> {
    let cell = cells().find(|cell| contains(cell.bounds, x, y))?;
    cell.stops()
        .find_map(|(_, value, bounds)| contains(bounds, x, y).then_some((cell.parameter, value)))
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    (r.origin.x..r.origin.x.saturating_add_unsigned(r.width)).contains(&x)
        && (r.origin.y..r.origin.y.saturating_add_unsigned(r.height)).contains(&y)
}

/// Change a native setting by whole encoder detents. Wave and Muffler
/// move between their physical switch positions in one detent.
#[must_use]
pub fn turn(current: Message, delta: i32) -> Option<Message> {
    // A stationary encoder leaves a valid native value between detents intact.
    if delta == 0 {
        return Parameter::from_message(current).map(|_| current);
    }

    let move_by = |from: u8, max: u8| {
        u8::try_from(i32::from(from).saturating_add(delta).max(0))
            .unwrap_or(max)
            .min(max)
    };

    // Count switch stops in physical order. Translate back to MIDI anchors
    // only after moving, so one click always reaches the neighboring stop.
    Some(match current {
        Message::Waveform(wave) => {
            Parameter::Waveform.message(move_by(u8::from(wave == Waveform::Square), 1) * 127)
        }
        Message::Muffler(muffler) => {
            let step = match muffler {
                Muffler::Off => 0,
                Muffler::One => 1,
                Muffler::Two => 2,
            };
            Parameter::Muffler.message([0, 64, 127][usize::from(move_by(step, 2))])
        }
        _ => {
            let (knob, position) = Knob::from_message(current)?;
            knob.message(move_by(position, knob.limits().1))
        }
    })
}

/// Read a rotary control in the physical units of the voice. Short attack
/// times retain microsecond precision, including the stock 1.5 ms region.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "303 readouts range from -1200 cents to 10000 microseconds."
)]
pub fn readout(message: Message) -> Option<(i32, &'static str)> {
    let (v, unit) = match message {
        Message::CutoffHz(hz) => (hz, "HZ"),
        Message::Resonance(v) | Message::Accent(v) | Message::Overdrive(v) => (100.0 * v, "%"),
        Message::EnvOctaves(oct) => (12.0 * oct, "SEMI"),
        Message::DecaySeconds(s) => (1000.0 * s, "MS"),
        Message::TuningSemitones(st) => (100.0 * st, "CENTS"),
        Message::AttackSeconds(s) if s > 0.0 && s < 0.010 => (1_000_000.0 * s, "US"),
        Message::AttackSeconds(s) => (1000.0 * s, "MS"),
        _ => return None,
    };
    Some(((v + 0.5 * v.signum()) as i32, unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_drawn_control_selects_its_encoder_binding() {
        let mut seen = [false; Parameter::ALL.len()];
        for cell in cells() {
            let p = cell.parameter;
            let at = cell.bounds.center();
            assert_eq!(hit(at.x, at.y), Some(p));
            assert_eq!(parameter(bank(p), usize::from(cell.encoder)), Some(p));
            for (_, value, bounds) in cell.stops() {
                let stop = bounds.center();
                assert_eq!(switch_value(stop.x, stop.y), Some((p, value)));
            }
            assert!(!seen[p as usize]);
            seen[p as usize] = true;
        }
        assert!(seen.into_iter().all(|v| v));
        assert_eq!(hit(1, 40), None);
        assert_eq!(hit(3, 232), Some(Parameter::Attack));
        assert_eq!(hit(249, 232), None);
        assert_eq!(hit(3, 282), None);
        assert_eq!(hit(480, 100), None);
    }

    #[test]
    fn stock_row_and_switch_travel_match_the_faceplate() {
        for (i, &(_, p)) in super::super::rack::DIALS[..6].iter().enumerate() {
            let x = i32::try_from(i).expect("six dials") * 80;
            assert_eq!(hit(x, 70), Some(p));
            assert_eq!(hit(x + 40, 117), Some(p));
            assert_eq!(hit(x + 79, 165), Some(p));
        }
        assert_eq!(switch_value(295, 51), None);
        for x in [330, 396] {
            assert_eq!(switch_value(x, 51), Some((Parameter::Waveform, 0)));
        }
        for x in [397, 461] {
            assert_eq!(switch_value(x, 51), Some((Parameter::Waveform, 127)));
        }
        for (x, value) in [(177, 0), (200, 64), (223, 127)] {
            assert_eq!(switch_value(x, 233), Some((Parameter::Muffler, value)));
        }
    }

    #[test]
    fn switches_move_to_the_next_physical_position() {
        for (p, value, delta, next) in [
            (Parameter::Waveform, 4, 1, 127),
            (Parameter::Waveform, 100, -1, 0),
            (Parameter::Muffler, 0, 1, 64),
            (Parameter::Muffler, 64, 1, 127),
            (Parameter::Muffler, 127, -2, 0),
        ] {
            assert_eq!(turn(p.message(value), delta), Some(p.message(next)));
        }
        assert_eq!(readout(Parameter::Tuning.message(64)), Some((0, "CENTS")));
    }

    #[test]
    fn factory_readouts_and_first_detents_use_native_precision() {
        let acid = crate::Program::from(crate::FactoryPreset::AcidHouse);
        let cutoff = acid.message(Parameter::Cutoff);
        let attack = acid.message(Parameter::Attack);
        assert_eq!(readout(cutoff), Some((315, "HZ")));
        assert_eq!(turn(cutoff, 1), Some(Message::CutoffHz(354.0)));
        assert_eq!(readout(attack), Some((1500, "US")));
        assert_eq!(turn(attack, 1), Some(Message::AttackSeconds(0.002)));
        for knob in Knob::ALL {
            let (lo, hi) = knob.limits();
            for i in lo..=hi {
                assert_eq!(Knob::from_message(knob.message(i)), Some((knob, i)));
            }
        }
    }
}
