//! Assignable wavetable programs and their four FM-1 encoders.

use crate::envelope::EnvelopeControls;
use wavegraph_wavetable::{Mode, Scan};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Parameter {
    Start,
    End,
    Time,
    Mode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Program {
    pub(super) scan: Scan,
    pub(super) position_envelope: EnvelopeControls,
    /// The performance encoder driving the Microwave's edit wheel.
    pub(super) cursor: u8,
}

impl Program {
    pub(super) const fn new(scan: Scan) -> Self {
        Self {
            scan,
            position_envelope: EnvelopeControls::WAVETABLE_POSITION,
            cursor: 0,
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A signed detent times 50 fits i16."
    )]
    pub(super) fn adjust(&mut self, parameter: Parameter, delta: i8) {
        const MODES: [Mode; 5] = [
            Mode::Stepped,
            Mode::Smooth,
            Mode::OneShot,
            Mode::PingPong,
            Mode::Envelope,
        ];
        let scan = &mut self.scan;
        match parameter {
            Parameter::Start => scan.start = scan.start.saturating_add_signed(delta).min(127),
            Parameter::End => scan.end = scan.end.saturating_add_signed(delta).min(127),
            Parameter::Time if scan.mode == Mode::Envelope => {
                self.position_envelope.turn([delta, 0, 0, 0]);
            }
            Parameter::Time => {
                scan.travel_ms = scan
                    .travel_ms
                    .saturating_add_signed(i16::from(delta) * 50)
                    .clamp(50, 8_000);
            }
            Parameter::Mode => {
                let i = crate::panel::turn_index(scan.mode as u8, delta, MODES.len());
                scan.mode = MODES[usize::from(i)];
            }
        }
    }
}
