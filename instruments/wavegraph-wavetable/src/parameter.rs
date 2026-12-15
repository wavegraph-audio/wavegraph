//! Native scan controls shared by rack hosts, MIDI, and the FM-1 panel.
use crate::{Mode, Scan};
use wavegraph_core::parameter::Descriptor;

/// Start position, also the initial percussion level on both organs.
pub const START: u16 = DESCRIPTORS[0].id;
/// End position.
pub const END: u16 = DESCRIPTORS[1].id;
/// One-way travel time in milliseconds.
pub const TIME: u16 = DESCRIPTORS[2].id;
/// Frame traversal law.
pub const MODE: u16 = DESCRIPTORS[3].id;

/// A scan setting addressed by a performance encoder or modulation source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Parameter {
    /// Initial frame position.
    Start,
    /// Destination frame position.
    End,
    /// Duration of a one-way sweep.
    Time,
    /// Frame traversal law.
    Mode,
}

const MODE_COUNT: i16 = 5;
const MODES: [Mode; MODE_COUNT as usize] = [
    Mode::Stepped,
    Mode::Smooth,
    Mode::OneShot,
    Mode::PingPong,
    Mode::Envelope,
];

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "A seven-bit position maps to 50 through 8000 ms."
)]
pub(crate) fn time(position: f32) -> f32 {
    // Reserve the first five increments for short key transients, including
    // 70 ms at CC value 2. Spread the other 7900 ms over 127 - 5 increments.
    let ms = if position <= 5.0 {
        50.0 + 10.0 * position
    } else {
        100.0 + (position - 5.0) * (7900.0 / 122.0)
    };
    f32::from((ms + 0.5) as u16)
}

#[cfg(feature = "catalog")]
pub(crate) fn time_position(ms: f32) -> f32 {
    // Invert both segments before a drag so the first edit starts at the
    // exact time selected by a remote client or a preset.
    if ms <= 100.0 {
        (ms - 50.0) / 10.0
    } else {
        5.0 + (ms - 100.0) * (122.0 / 7900.0)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Five choices fit in u8."
)]
pub(crate) fn mode(position: f32) -> f32 {
    f32::from((0.5 + position * (4.0 / 127.0)) as u8)
}

/// Scan controls in encoder order. TIME always describes a traversal, even
/// while the position envelope controls frame selection.
pub const DESCRIPTORS: &[Descriptor] = &[
    Descriptor::controller::<16>("start", "START"),
    Descriptor::controller::<74>("end", "END"),
    Descriptor {
        min: 50.,
        max: 8000.,
        unit: "ms",
        from_midi: |v| time(f32::from(v.min(127))),
        ..Descriptor::controller::<75>("time", "TIME")
    },
    Descriptor {
        max: 4.,
        choices: &["step", "smooth", "once", "pingpong", "env"],
        from_midi: |v| mode(f32::from(v.min(127))),
        ..Descriptor::controller::<80>("mode", "MODE")
    },
];

impl Scan {
    /// Encoder steps from 50 ms to 8 s. Five 10 ms steps reach 100 ms,
    /// then (8000 - 100) / 50 = 158 longer steps cover the rest.
    pub const LAST_TIME: u8 = 163;

    /// Lower encoder detent for the current traversal time.
    #[must_use]
    pub fn time_index(self) -> u8 {
        let ms = self.travel_ms.min(8_000);
        // Above 100 ms, 5 + (ms - 100) / 50 equals 3 + ms / 50.
        let index = if ms <= 100 {
            ms.saturating_sub(50) / 10
        } else {
            (ms / 50).saturating_add(3)
        };
        u8::try_from(index).unwrap_or(Self::LAST_TIME)
    }

    /// Move a relative encoder. Positions and time stop at their endpoints,
    /// and the five modes wrap. Zero leaves an off-grid native value intact.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Times are bounded by 8000 ms. Five scan modes fit in i16."
    )]
    pub fn turn(&mut self, parameter: Parameter, delta: i8) {
        if delta == 0 {
            return;
        }
        match parameter {
            Parameter::Start => self.start = self.start.saturating_add_signed(delta).min(127),
            Parameter::End => self.end = self.end.saturating_add_signed(delta).min(127),
            Parameter::Time => {
                let mut index = self.time_index();
                let ms = |i: u8| {
                    let i = u16::from(i);
                    if i <= 5 { 50 + 10 * i } else { 50 * (i - 3) }
                };
                // Between detents, a left turn first reaches the lower one.
                if delta < 0 && self.travel_ms > ms(index) {
                    index += 1;
                }
                self.travel_ms = ms(index.saturating_add_signed(delta).min(Self::LAST_TIME));
            }
            Parameter::Mode => {
                let i = (self.mode as i16 + i16::from(delta)).rem_euclid(MODE_COUNT);
                self.mode = MODES[usize::from(i.cast_unsigned())];
            }
        }
    }

    /// Read a scan control in its native units.
    #[must_use]
    pub fn value(self, id: u16) -> Option<f32> {
        Some(match id {
            START => f32::from(self.start),
            END => f32::from(self.end),
            TIME => f32::from(self.travel_ms),
            MODE => f32::from(self.mode as u8),
            _ => return None,
        })
    }

    /// Apply one validated control. Return false without changing the scan
    /// for an unknown ID, fractional setting, or value outside its range.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Each descriptor bounds its integer field."
    )]
    pub fn set(&mut self, id: u16, value: f32) -> bool {
        if !DESCRIPTORS.iter().any(|d| d.id == id && d.accepts(value)) {
            return false;
        }
        match id {
            START => self.start = value as u8,
            END => self.end = value as u8,
            TIME => self.travel_ms = value as u16,
            MODE => self.mode = MODES[value as usize],
            _ => return false,
        }
        true
    }
}
