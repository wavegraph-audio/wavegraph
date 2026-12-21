//! Longer echo taps. Both rings continuously record the feedback signal, so
//! changing time across a rate boundary can use the same live-tap crossfade.

use wavegraph_delay::DelayLine;

/// Box-filter at write time, store logarithmic eight-bit PCM, and interpolate
/// adjacent group centers at read time. The native PCM16 tap covers short times.
#[derive(Debug)]
pub(super) struct History<'a, const STRIDE: usize> {
    line: DelayLine<'a, u8>,
    phase: usize,
    sum: i32,
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Strides are 4 or 16 and tap distances are bounded by the allocated line"
)]
impl<'a, const STRIDE: usize> History<'a, STRIDE> {
    pub(super) fn new(line: &'a mut [u8]) -> Option<Self> {
        if line.len() < 2 || line.len().checked_mul(STRIDE).is_none() {
            return None;
        }
        Some(Self {
            line: DelayLine::new(line)?,
            phase: 0,
            sum: 0,
        })
    }

    pub(super) fn capacity(&self) -> usize {
        (self.line.capacity() - 1) * STRIDE
    }

    pub(super) fn clear(&mut self) {
        self.line.clear();
        self.phase = 0;
        self.sum = 0;
    }

    // Rotating an empty ring is inaudible, but its averaging window is
    // anchored to the sample clock even while the input is silent.
    pub(super) fn skip_empty(&mut self, frames: usize) {
        self.phase = (self.phase + frames % STRIDE) % STRIDE;
    }

    pub(super) fn push(&mut self, sample: i16) {
        self.push_sum(i32::from(sample), 1);
    }

    pub(super) fn remaining(&self) -> usize {
        STRIDE - self.phase
    }

    // The sum covers consecutive PCM16 writes within this averaging window.
    // Keep all the low bits until the window is complete, even across blocks.
    pub(super) fn push_sum(&mut self, sum: i32, frames: usize) {
        debug_assert!(frames <= self.remaining());
        self.sum += sum;
        self.phase += frames;
        if self.phase == STRIDE {
            let mean = self.sum >> STRIDE.trailing_zeros();
            self.line.write(encode(mean));
            self.phase = 0;
            self.sum = 0;
        }
    }

    pub(super) fn tap(&self, frames: usize) -> i32 {
        let age = frames.saturating_sub(self.phase + STRIDE / 2);
        let back = 1 + age / STRIDE;
        // Interpolate in linear PCM. Averaging the stored logarithmic
        // codes would give the wrong level and can even flip the sign.
        let (a, b) = self.line.read_pair(back);
        let near = decode(a);
        let far = decode(b);
        let fraction = i32::try_from(age % STRIDE).expect("fraction of one group");
        near + (((far - near) * fraction) >> STRIDE.trailing_zeros())
    }
}

// Sign, a three-bit exponent and a four-bit mantissa. Zero is acoustic silence.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "Biased PCM16 magnitude fits the eight logarithmic segments"
)]
fn encode(sample: i32) -> u8 {
    let mag = sample.unsigned_abs().min(32_635) + 132;
    let exponent = 24 - mag.leading_zeros();
    // Each decoded magnitude is at the center of its quantization interval.
    // Keep one extra mantissa bit and subtract half a step before truncating
    // to select the largest decoded magnitude no louder than the input.
    let half_steps = (exponent << 5) | ((mag >> (exponent + 2)) & 31);
    let code = (half_steps.saturating_sub(1) >> 1) as u8;
    (u8::from(sample < 0) << 7) | code
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Eight logarithmic segments decode into signed PCM16"
)]
fn decode(code: u8) -> i32 {
    let mag = ((132 + 8 * i32::from(code & 15)) << ((code >> 4) & 7)) - 132;
    if code & 128 == 0 { mag } else { -mag }
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn companding_never_adds_magnitude_to_feedback() {
        for sample in i16::MIN..=i16::MAX {
            let sample = i32::from(sample);
            let code = encode(sample);
            let decoded = decode(code);
            assert!(decoded.unsigned_abs() <= sample.unsigned_abs());
            assert!(decoded == 0 || decoded.signum() == sample.signum());
            let magnitude = code & 127;
            assert!(
                magnitude == 127 || decode(magnitude + 1).unsigned_abs() > sample.unsigned_abs()
            );
        }
    }
}
