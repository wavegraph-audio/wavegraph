//! For odd N the type-IV half-sample offsets reduce to a permutation
//! and odd multiples of a pi/4 rotation.

use num_complex::Complex;

use super::type1_convert_to_fft::InnerFft;
use crate::dct::{Dct4, DctNum, Dst4, RequiredScratch, TransformType4, checked_scratch};
use crate::{Length, SharedFft, TransformError};

/// DCT-IV and DST-IV via an odd-length forward FFT of the same size.
#[derive(Debug)]
pub struct Type4ConvertToFftOdd<T>(InnerFft<T>);

impl<T: DctNum> Type4ConvertToFftOdd<T> {
    /// Builds an odd-length transform.
    ///
    /// # Errors
    ///
    /// Returns an error unless the FFT is forward, has odd length, and its input
    /// and scratch fit in one slice of real scalars.
    pub fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        let inner = InnerFft::new(fft)?;
        if inner.len.is_multiple_of(2) {
            return Err(TransformError::InvalidLength);
        }
        Ok(Self(inner))
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "index reflection stays within the block and phase rotations use real samples"
    )]
    fn transform<const SINE: bool>(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.0.split(scratch);
        let n = self.len();

        // Let j = (N-1)/2 + 4p. Then the cosine phase at output k is
        // pi (j+1/2)(k+1/2)/N = (2k+1)(pi/4 + 2 pi p/N).
        // For odd N, the N choices of p visit each input once after
        // folding the indices back to [0, N). Reversing x first turns
        // the cosine into (-1)^k times the sine.
        let sample = |j| buffer[if SINE { n - 1 - j } else { j }];

        // Cosine is even at the left boundary and odd at the right.
        // Extend x as [x, -reverse(x), -x, reverse(x), x], consuming
        // every fourth term without constructing the full extension.
        let mut cells = block.iter_mut();
        let mut start = n / 2;
        for (reverse, negate) in [
            (false, false),
            (true, true),
            (false, true),
            (true, false),
            (false, false),
        ] {
            while start < n {
                let Some(cell) = cells.next() else { break };
                let x = sample(if reverse { n - 1 - start } else { start });
                *cell = Complex::from(if negate { -x } else { x });
                start += 4;
            }
            start = start.saturating_sub(n);
        }
        self.0.fft.process_with_scratch(block, work)?;

        // The bin (2k+1) mod N runs through the odd indices and then
        // the even ones. Each remaining angle (2k+1) pi/4 has sine
        // and cosine of magnitude 1/sqrt(2). Their signs cycle in
        // pairs. Negate odd outputs for the sine transform.
        let bins = block
            .iter()
            .skip(1)
            .step_by(2)
            .chain(block.iter().step_by(2));
        for (k, (out, bin)) in buffer.iter_mut().zip(bins).enumerate() {
            let odd = k % 2 == 1;
            let sum = if odd {
                bin.im - bin.re
            } else {
                bin.re + bin.im
            };
            let negate = (k & 2 != 0) ^ (SINE && odd);
            *out = (if negate { -sum } else { sum }) * T::FRAC_1_SQRT_2();
        }
        Ok(())
    }
}

impl<T: DctNum> Dct4<T> for Type4ConvertToFftOdd<T> {
    fn process_dct4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.transform::<false>(buffer, scratch)
    }
}

impl<T: DctNum> Dst4<T> for Type4ConvertToFftOdd<T> {
    fn process_dst4_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.transform::<true>(buffer, scratch)
    }
}

impl<T: DctNum> TransformType4<T> for Type4ConvertToFftOdd<T> {}

impl<T> Length for Type4ConvertToFftOdd<T> {
    fn len(&self) -> usize {
        self.0.len
    }
}

impl<T> RequiredScratch for Type4ConvertToFftOdd<T> {
    fn get_scratch_len(&self) -> usize {
        self.0.scratch_len
    }
}
