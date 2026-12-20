//! Stereo DJ filter. Two identical bilinear one-pole sections give a 12 dB/octave slope.

use core::f32::consts::PI;
use wavegraph::SAMPLE_RATE;
use wavegraph_core::sample::I24;

const DRY: [f32; 3] = [1.0, 0.0, 0.0];

#[derive(Clone, Copy)]
pub(super) struct Filter {
    coefficients: [f32; 3],
    target: [f32; 3],
    step: [f32; 3],
    remaining: u8,
    state: [f32; 2],
}

impl Default for Filter {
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
impl Filter {
    #[allow(
        clippy::cast_precision_loss,
        reason = "The desktop sample rate fits f32 exactly"
    )]
    pub(super) fn set(&mut self, position: i8) {
        self.target = if position == 0 {
            DRY
        } else {
            let amount = f32::from(position.unsigned_abs().min(64)) / 64.0;
            let sweep = if position < 0 { 1.0 - amount } else { amount };
            let cutoff = 30.0 * 600.0_f32.powf(sweep);
            let g = (PI * cutoff / SAMPLE_RATE as f32).tan();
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

    pub(super) fn clear(&mut self) {
        self.state = [0.0; 2];
        self.coefficients = self.target;
        self.remaining = 0;
    }

    pub(super) fn transition_frames(&self) -> usize {
        usize::from(self.remaining)
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Q23 samples fit f32 exactly and the output clips to the PCM rails"
    )]
    pub(super) fn process(&mut self, samples: &mut [I24]) {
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
            for state in &mut self.state {
                let y = b0 * x + *state;
                *state = b1 * x + pole * y;
                x = y;
            }
            *sample = I24::from_pcm_i32(x as i32);
        }
    }
}
