//! One editable FM program per assigned channel.

use crate::envelope::{EnvelopeControls, EnvelopeTarget};
use wavegraph_fm::{Patch, Ratio};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Parameter {
    Ratio,
    Index,
    Decay,
    Feedback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Controls {
    pub(super) program: u8,
    pub(super) patch: Patch,
}

impl Controls {
    const MARIMBA: u8 = 3;
    pub(super) const INITIAL: Self = Self::from_program(Self::MARIMBA);

    pub(super) fn is_marimba(&self) -> bool {
        self.program == Self::MARIMBA
    }

    const fn from_program(program: u8) -> Self {
        Self {
            program,
            patch: Patch::PRESETS[program as usize].1,
        }
    }

    pub(super) fn select(&mut self, detents: i8) {
        if detents == 0 {
            return;
        }
        let next = crate::panel::turn_index(self.program, detents, Patch::PRESETS.len());
        if self.program != next {
            *self = Self::from_program(next);
        }
    }

    pub(super) fn adjust(&mut self, parameter: Parameter, delta: i8) {
        let patch = &mut self.patch;
        match parameter {
            Parameter::Ratio => {
                let i = (patch.ratio as usize).saturating_add_signed(isize::from(delta));
                patch.ratio = Ratio::ALL[i.min(Ratio::ALL.len().saturating_sub(1))];
            }
            Parameter::Index => patch.index = patch.index.saturating_add_signed(delta).min(127),
            Parameter::Decay => patch.modulator.decay = patch.modulator.decay.turn(delta),
            Parameter::Feedback => {
                patch.feedback = patch.feedback.saturating_add_signed(delta).min(127);
            }
        }
    }

    pub(super) fn envelope(&self, which: EnvelopeTarget) -> EnvelopeControls {
        let shape = match which {
            EnvelopeTarget::Amp => self.patch.carrier,
            EnvelopeTarget::Modulation => self.patch.modulator,
            EnvelopeTarget::Pitch => self.patch.pitch,
        };
        EnvelopeControls::new(shape.adsr())
    }

    pub(super) fn turn_envelope(&mut self, which: EnvelopeTarget, knobs: [i8; 4]) {
        let shape = match which {
            EnvelopeTarget::Amp => &mut self.patch.carrier,
            EnvelopeTarget::Modulation => &mut self.patch.modulator,
            EnvelopeTarget::Pitch => &mut self.patch.pitch,
        };
        shape.turn(knobs);
    }

    pub(super) fn turn_depth(&mut self, detents: i8) {
        self.patch.pitch_cents = self
            .patch
            .pitch_cents
            .saturating_add(i16::from(detents).saturating_mul(10))
            .clamp(-1200, 1200);
    }
}
