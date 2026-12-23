//! A DJ filter for one mono bus or one side of a stereo deck.

use core::f32::consts::PI;
use wavegraph_core::sample::I24;

const DRY: [f32; 3] = [1.0, 0.0, 0.0];

/// Two identical first-order sections with a 64-frame coefficient ramp.
/// The sample rate is in Hz. Zero on the dial bypasses both sections.
#[derive(Clone, Copy, Debug)]
pub struct DjFilter<const SAMPLE_RATE: u32> {
    coefficients: [f32; 3],
    target: [f32; 3],
    step: [f32; 3],
    remaining: u8,
    state: [f32; 2],
}

impl<const SAMPLE_RATE: u32> Default for DjFilter<SAMPLE_RATE> {
    fn default() -> Self {
        Self {
            coefficients: DRY,
            target: DRY,
            step: [0.0; 3],
            remaining: 0,
            state: [0.0; 2],
        }
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Bounded filter coefficients and Q23 samples"
)]
impl<const SAMPLE_RATE: u32> DjFilter<SAMPLE_RATE> {
    /// Sweep from low-pass (-64) through dry (0) to high-pass (+64).
    /// Call on a change, since each edit starts a fresh ramp.
    #[allow(
        clippy::cast_precision_loss,
        reason = "An audio sample rate fits f32 exactly"
    )]
    pub fn set(&mut self, position: i8) {
        self.target = if position == 0 {
            DRY
        } else {
            let amount = f32::from(position.unsigned_abs().min(64)) / 64.0;
            let sweep = if position < 0 { 1.0 - amount } else { amount };
            // The endpoints are 30 Hz and 18 kHz, a ratio of 600. Equal
            // turns span equal frequency ratios. Leave a margin below
            // Nyquist even if an application runs below 40 kHz.
            let rate = SAMPLE_RATE.max(1) as f32;
            let cutoff = (30.0 * libm::powf(600.0, sweep)).min(0.45 * rate);
            // Substitute (1-z^-1)/(1+z^-1) for s in g/(s+g) and s/(s+g).
            // Prewarping g puts the analog corner at the requested digital
            // frequency. Dividing through by 1+g gives a shared denominator
            // 1-pole*z^-1 and either a sum or a difference in the numerator.
            let g = crate::prewarp(PI * cutoff / rate);
            let pole = (1.0 - g) / (1.0 + g);
            if position < 0 {
                let b = g / (1.0 + g);
                [b, b, pole]
            } else {
                let b = 1.0 / (1.0 + g);
                [b, -b, pole]
            }
        };
        self.remaining = 64;
        self.step = core::array::from_fn(|i| (self.target[i] - self.coefficients[i]) / 64.0);
    }

    /// Drop both delay states and settle immediately on the assigned cutoff.
    pub fn clear(&mut self) {
        self.state = [0.0; 2];
        self.coefficients = self.target;
        self.remaining = 0;
    }

    /// Frames remaining until the most recent edit has settled.
    #[must_use]
    pub fn transition_frames(&self) -> usize {
        usize::from(self.remaining)
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Q23 samples fit f32 exactly and the output clips to the PCM rails"
    )]
    /// Process a mono block. A settled bypass preserves the input bits.
    pub fn process(&mut self, samples: &mut [I24]) {
        for sample in samples {
            if self.remaining != 0 {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.coefficients = self.target;
                } else {
                    for (value, step) in self.coefficients.iter_mut().zip(self.step) {
                        *value += step;
                    }
                }
            } else if self.target == DRY {
                self.state = [0.0; 2];
                return;
            }
            let [b0, b1, pole] = self.coefficients;
            let mut x = sample.inner() as f32;
            // Each transposed section needs one delayed sum. Cascading
            // two gives a 12 dB/octave stop band without a second input.
            for state in &mut self.state {
                let y = b0 * x + *state;
                *state = b1 * x + pole * y;
                x = y;
            }
            *sample = I24::from_pcm_i32(x as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dc_or_nyquist_and_returns_to_unity() {
        let mut f = DjFilter::<44118>::default();
        for position in [-32, 32] {
            f.set(position);
            let mut stop = core::array::from_fn::<_, 512, _>(|i| {
                I24::new_unchecked(if position < 0 && i % 2 == 0 {
                    -65536
                } else {
                    65536
                })
            });
            f.process(&mut stop);
            assert!(stop[511].inner().unsigned_abs() < 4);
            f.set(0);
            assert_eq!(f.transition_frames(), 64);
            let input = I24::new_unchecked(131071);
            let mut dry = [input; 80];
            f.process(&mut dry);
            assert_eq!(dry[64..], [input; 16]);
        }
    }
}
