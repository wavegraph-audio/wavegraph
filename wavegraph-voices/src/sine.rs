//! Phase modulation with a wrapping oscillator and an optional one-sample
//! feedback path. Both use the same quarter-wave lookup as [`sine_q15`].

/// A sine oscillator driven by a phase increment and a phase offset.
///
/// Both inputs use 2^32 counts per turn. The increment sets the pitch.
/// The offset changes only the current lookup, so modulating the phase
/// with another operator leaves the underlying tuning intact.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SineOperator(u32);

impl SineOperator {
    /// Start at the rising zero crossing.
    pub const ZERO: Self = Self(0);

    /// Read a signed Q15 sample, then advance by `step` for the next frame.
    #[inline]
    pub fn tick(&mut self, step: u32, offset: i32) -> i32 {
        let sample = sine_q15(self.0.wrapping_add_signed(offset));
        self.0 = self.0.wrapping_add(step);
        sample
    }
}

/// A sine operator that also modulates itself with its previous output.
///
/// The delayed sample belongs to the operator. Keeping it here lets a
/// feed-forward graph evaluate the whole operator exactly once per frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FeedbackSine {
    oscillator: SineOperator,
    previous: i32,
}

impl FeedbackSine {
    /// Start at phase zero with an empty delay.
    pub const ZERO: Self = Self {
        oscillator: SineOperator::ZERO,
        previous: 0,
    };

    /// Silence the feedback path without resetting the oscillator's phase.
    pub fn clear_history(&mut self) {
        self.previous = 0;
    }

    /// Add `feedback` phase counts per unit of the previous Q15 sample
    /// to the external phase offset. Return the new raw Q15 sample.
    #[inline]
    pub fn tick(&mut self, step: u32, offset: i32, feedback: i32) -> i32 {
        // Both terms are offsets modulo one turn. Save the unscaled sine
        // before any downstream envelope or modulation depth is applied.
        let phase = offset.wrapping_add(self.previous.wrapping_mul(feedback));
        self.previous = self.oscillator.tick(step, phase);
        self.previous
    }
}

// round(32767 * sin(i * π / 128)) over one quadrant.
const SINE: [i16; 65] = [
    0, 804, 1608, 2410, 3212, 4011, 4808, 5602, 6393, 7179, 7962, 8739, 9512, 10278, 11039, 11793,
    12539, 13279, 14010, 14732, 15446, 16151, 16846, 17530, 18204, 18868, 19519, 20159, 20787,
    21403, 22005, 22594, 23170, 23731, 24279, 24811, 25329, 25832, 26319, 26790, 27245, 27683,
    28105, 28510, 28898, 29268, 29621, 29956, 30273, 30571, 30852, 31113, 31356, 31580, 31785,
    31971, 32137, 32285, 32412, 32521, 32609, 32678, 32728, 32757, 32767,
];

/// Interpolated sine at a wrapping 32-bit phase (one turn), in −32767..=32767.
#[must_use]
#[inline]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Quarter-wave interpolation fits i32"
)]
pub fn sine_q15(phase: u32) -> i32 {
    let quarter = phase & 0x3fff_ffff;
    let folded = if phase & 0x4000_0000 == 0 {
        quarter
    } else {
        (1 << 30) - quarter
    };
    let index = (folded >> 24) as usize;
    let a = i32::from(SINE[index]);
    let b = i32::from(SINE[(index + 1).min(64)]);
    let frac = i32::from(((folded >> 16) & 255) as u8);
    let sample = a + (((b - a) * frac) >> 8);
    if phase & 0x8000_0000 == 0 {
        sample
    } else {
        -sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modulation_offsets_the_lookup_only() {
        let mut sine = SineOperator::ZERO;
        let quarter = 1 << 30;
        assert_eq!(sine.tick(quarter, 1 << 30), 32767);
        assert_eq!(sine.tick(quarter, 0), 32767);
        assert_eq!(sine.tick(quarter, 0), 0);
        assert_eq!(sine.tick(quarter, 0), -32767);
        assert_eq!(sine.tick(quarter, 0), 0);
    }

    #[test]
    fn clearing_feedback_preserves_pitch_and_phase() {
        let mut sine = FeedbackSine::ZERO;
        let quarter = 1 << 30;
        assert_eq!(sine.tick(quarter, 1 << 30, 16384), 32767);
        assert_eq!(
            sine.tick(quarter, 0, 16384),
            sine_q15(quarter + 32767 * 16384)
        );
        sine.clear_history();
        assert_eq!(sine.tick(quarter, 0, 16384), 0);
        assert_eq!(sine.tick(quarter, 0, 16384), -32767);
    }
}
