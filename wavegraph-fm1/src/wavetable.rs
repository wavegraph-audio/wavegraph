//! Assignable wavetable programs and their four FM-1 encoders.

use crate::{envelope::EnvelopeControls, panel::Polyphony};
pub(super) use wavegraph_wavetable::Parameter;
use wavegraph_wavetable::{Mode, PRESETS, Preset, Scan};

pub(super) const fn is_organ(bank: u8) -> bool {
    matches!(bank, 0 | 1)
}

/// The organ pair shares keyboard and amp edits, as do the original
/// WaveEdit banks. Keep the inactive pair here while the track owns the
/// live controls. Each bank retains its own scan and position envelope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Programs {
    pub(super) programs: [Program; PRESETS.len()],
    pub(super) transpose: i8,
    pub(super) polyphony: Polyphony,
    pub(super) amp: EnvelopeControls,
}

impl Programs {
    pub(super) const INITIAL: Self = Self {
        programs: [
            Program::new(Preset::HOUSE.scan),
            Program::new(Preset::ANALOG.scan),
            Program::new(Preset::RESONANT.scan),
            Program::new(Preset::VOCAL.scan),
        ],
        transpose: Preset::RESONANT.transpose,
        polyphony: Polyphony::INITIAL,
        amp: EnvelopeControls::WAVETABLE,
    };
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

    pub(super) fn adjust(&mut self, parameter: Parameter, delta: i8) {
        if parameter == Parameter::Time && self.scan.mode == Mode::Envelope {
            self.position_envelope.turn([delta, 0, 0, 0]);
        } else {
            self.scan.turn(parameter, delta);
        }
    }
}
