use super::Waveform;

/// The phase split and Q15 slopes for one oscillator cycle.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    split: u16,
    rise: u32,
    fall: u16,
}

#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "The split is 8192..=32768. Each Q15 slope times its own segment fits in 30 bits."
)]
impl Shape {
    pub(super) const NEUTRAL: Self = Self {
        split: 32768,
        rise: 32768,
        fall: 32768,
    };

    pub(super) fn new(percent: u8) -> Self {
        let split = 32768 - 24576 * u32::from(percent.min(100)) / 100;
        Self {
            split: split as u16,
            rise: (1 << 30) / split,
            fall: ((1 << 30) / (65536 - split)) as u16,
        }
    }

    /// Map the two unequal portions of the cycle onto two equal half waves.
    fn skew(self, phase: u32) -> u32 {
        let pos = phase >> 16;
        let split = u32::from(self.split);
        let warped = if pos < split {
            (pos * self.rise) >> 15
        } else {
            32768 + (((pos - split) * u32::from(self.fall)) >> 15)
        };
        warped << 16
    }

    /// Sweep the pulse edge over the width chosen by the shape control.
    pub(super) fn pulse(self, phase: u32, motion: u16) -> i32 {
        // The switch starts halfway through the 65536-count cycle.
        // At maximum motion it reaches split. Interpolate the distance
        // back to the midpoint with the remaining fraction in Q15.
        let split = u32::from(self.split);
        let edge = split + (((32768 - split) * (32768 - u32::from(motion))) >> 15);
        if phase >> 16 < edge {
            return 32767;
        }

        // Balance positive and negative area for this instantaneous width.
        // The high part contributes 32767 * edge. Spread its opposite
        // over the remaining counts. Rounding costs less than one Q15
        // unit, though a moving edge can still shift the sampled mean.
        -(32767 * edge / (65536 - edge)).cast_signed()
    }

    pub(super) fn sample(self, waveform: Waveform, phase: u32) -> i32 {
        if self.split == Self::NEUTRAL.split {
            return waveform.sample(phase);
        }
        match waveform {
            Waveform::Square => {
                if phase >> 16 < u32::from(self.split) {
                    32767
                } else {
                    // Balance the area of the shorter high pulse over a full cycle.
                    32768 - 2 * i32::from(self.fall)
                }
            }
            Waveform::Triangle => waveform.sample(self.skew(phase)),
            Waveform::Sine => {
                // Split at the extrema so both portions still have zero mean.
                const QUARTER: u32 = 1 << 30;
                waveform.sample(self.skew(phase.wrapping_add(QUARTER)).wrapping_sub(QUARTER))
            }
            Waveform::Sawtooth => {
                // Mix up to 75% triangle into the ramp, leaving a single falling edge.
                let ramp = waveform.sample(phase);
                let blend = 32768 - i32::from(self.split);
                ramp + (((Waveform::Triangle.sample(phase) - ramp) * blend) >> 15)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The sums cover one 65536-point cycle of Q15 samples or Q30 products."
    )]
    fn shape_changes_each_wave_without_shifting_its_mean_or_losing_the_fundamental() {
        for wave in [
            Waveform::Square,
            Waveform::Sawtooth,
            Waveform::Triangle,
            Waveform::Sine,
        ] {
            for percent in [0, 1, 25, 50, 99, 100, 255] {
                let shape = Shape::new(percent);
                let mut sum = 0_i64;
                let mut sin = 0_i64;
                let mut cos = 0_i64;
                let mut changed = false;
                for t in 0..65536_u32 {
                    let phase = t << 16;
                    let sample = shape.sample(wave, phase);
                    assert!((-32768..=32767).contains(&sample));
                    sum += i64::from(sample);
                    sin += i64::from(sample) * i64::from(Waveform::Sine.sample(phase));
                    cos += i64::from(sample)
                        * i64::from(Waveform::Sine.sample(phase.wrapping_add(1 << 30)));
                    changed |= sample != wave.sample(phase);
                }
                assert!(
                    sum.abs() < 4 * 65536,
                    "wave={wave:?} shape={percent} sum={sum}"
                );
                assert_eq!(changed, percent != 0);
                // At least one component of the fundamental exceeds 1/16 full scale.
                assert!(sin.abs().max(cos.abs()) > (1_i64 << 41));
            }
        }
    }

    #[test]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The sum fits in 32 signed bits."
    )]
    fn a_moving_edge_preserves_peak_and_balances_both_pulse_areas() {
        for (depth, motion, high) in [
            (0, 32767, 32768),
            (100, 0, 32768),
            (100, 16384, 20480),
            (100, 32767, 8192),
        ] {
            let shape = Shape::new(depth);
            let mut area = 0_i64;
            for pos in 0..65536 {
                let y = shape.pulse(pos << 16, motion);
                assert_eq!(y > 0, pos < high);
                assert!((-32767..=32767).contains(&y));
                area += i64::from(y);
            }
            assert!(area.abs() < 65536);
        }
    }

    #[test]
    fn full_shape_has_one_eighth_pulse_width() {
        let shape = Shape::new(100);
        assert!(shape.sample(Waveform::Square, (1 << 29) - 1) > 0);
        assert!(shape.sample(Waveform::Square, 1 << 29) < 0);
        assert!(shape.sample(Waveform::Square, u32::MAX) < 0);
    }
}
