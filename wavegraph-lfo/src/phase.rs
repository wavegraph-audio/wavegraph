//! Fixed-point oscillator phase shared by control-rate and audio-rate LFOs.

/// A frame-timed rate change. An optional phase anchors the next sample to transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhaseControl {
    /// Fraction of a full turn per audio frame in Q0.32.
    pub increment: u32,
    /// Phase of the next sample in Q0.32, or None to preserve continuity.
    pub phase: Option<u32>,
}

/// A wrapping oscillator whose full turn is 2³² units.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Phase {
    position: u32,
    increment: u32,
}

impl Phase {
    /// Stationary at the start of a cycle.
    pub const ZERO: Self = Self {
        position: 0,
        increment: 0,
    };

    /// Apply control at the start of a render span.
    pub fn control(&mut self, control: PhaseControl) {
        self.increment = control.increment;
        if let Some(position) = control.phase {
            self.position = position;
        }
    }

    /// Current position before advancing the oscillator.
    #[must_use]
    pub const fn position(self) -> u32 {
        self.position
    }

    /// Current phase increase per audio frame.
    #[must_use]
    pub const fn increment(self) -> u32 {
        self.increment
    }

    /// Seek without changing rate.
    pub fn seek(&mut self, position: u32) {
        self.position = position;
    }

    /// Advance any number of frames without evaluating the waveform.
    #[allow(clippy::cast_possible_truncation, reason = "Q0.32 phase is modular")]
    pub fn advance(&mut self, frames: usize) {
        // Repeating a step n times adds n * increment modulo 2^32.
        // Higher bits of n contribute only whole cycles.
        self.position = self
            .position
            .wrapping_add(self.increment.wrapping_mul(frames as u32));
    }

    /// Triangle starting at its negative peak, for signed Q15 audio modulation.
    #[must_use]
    #[allow(clippy::arithmetic_side_effects, reason = "The high word fits i32")]
    pub fn triangle_q15(self) -> i32 {
        let ramp = i32::from((self.position >> 16) as u16);
        if ramp < 32768 {
            2 * ramp - 32768
        } else {
            98302 - 2 * ramp
        }
    }

    /// Triangle from zero to 32767 and back, for one-sided sweeps.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "The signed triangle returns even values from -32768 to 32766."
    )]
    pub fn unipolar_triangle_q15(self) -> u16 {
        // Shift the negative peak to zero and halve the excursion. The
        // two legs become ramp and 65535 - ramp, with no rounding loss.
        ((self.triangle_q15() + 32768) >> 1) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unipolar_triangle_matches_the_folded_ramp_at_every_high_word() {
        let mut phase = Phase::ZERO;
        for hi in 0..=u16::MAX {
            phase.seek(u32::from(hi) << 16);
            assert_eq!(phase.unipolar_triangle_q15(), hi.min(!hi));
        }
    }
}
