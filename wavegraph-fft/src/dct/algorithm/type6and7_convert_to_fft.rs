//! DST-VI and its transpose DST-VII via an odd-period Fourier sum.

use num_complex::Complex;

use super::type1_convert_to_fft::InnerFft;
use crate::dct::{DctNum, Dst6, Dst6And7, Dst7, RequiredScratch, checked_scratch};
use crate::{Length, SharedFft, TransformError};

/// DST-VI and DST-VII of length N via a forward FFT of length 2N + 1.
#[derive(Debug)]
pub struct Dst6And7ConvertToFft<T>(InnerFft<T>);

impl<T: DctNum> Dst6And7ConvertToFft<T> {
    /// Builds a transform of length `fft.len() / 2`, rounding down.
    ///
    /// # Errors
    ///
    /// Returns an error unless the FFT is forward, has odd length at least three,
    /// and its input and scratch fit in one slice of real scalars.
    pub fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        let inner = InnerFft::new(fft)?;
        if inner.len < 3 || inner.len.is_multiple_of(2) {
            return Err(TransformError::InvalidLength);
        }
        Ok(Self(inner))
    }
}

impl<T: DctNum> Dst6<T> for Dst6And7ConvertToFft<T> {
    fn process_dst6_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.0.split(scratch);

        // With M = 2N + 1, bin p needs sin(2 pi p (2j+1)/M).
        // The real part of i exp(-i theta) is sin(theta), so place
        // each input in the imaginary lane at odd index 2j+1.
        block[0] = Complex::from(T::zero());
        for (pair, &x) in block[1..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(buffer.iter())
        {
            pair[0] = Complex::new(T::zero(), x);
            pair[1] = Complex::from(T::zero());
        }
        self.0.fft.process_with_scratch(block, work)?;

        // For odd k use p=(k+1)/2. For even k use p=(M-k-1)/2
        // since sin((2j+1) pi - theta) = sin(theta).
        let (odd, even) = block[1..].split_at(self.len() / 2);
        for (out, bin) in buffer.iter_mut().skip(1).step_by(2).zip(odd) {
            *out = bin.re;
        }
        for (out, bin) in buffer.iter_mut().step_by(2).rev().zip(even) {
            *out = bin.re;
        }
        Ok(())
    }
}

impl<T: DctNum> Dst7<T> for Dst6And7ConvertToFft<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "reflection and scaling use real samples"
    )]
    fn process_dst7_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.0.split(scratch);

        // Transpose the DST-VI bin permutation. At positions p and
        // M-p store -x and x so the pair contributes 2i sin(theta) x.
        let values = buffer
            .iter()
            .skip(1)
            .step_by(2)
            .chain(buffer.iter().step_by(2).rev());
        block[0] = Complex::from(T::zero());
        let (front, back) = block[1..].split_at_mut(self.len());
        for ((a, b), &x) in front.iter_mut().zip(back.iter_mut().rev()).zip(values) {
            *a = Complex::from(-x);
            *b = Complex::from(x);
        }
        self.0.fft.process_with_scratch(block, work)?;

        // Read the odd bins 2j+1 and cancel the factor of two.
        for (out, bin) in buffer.iter_mut().zip(block.iter().skip(1).step_by(2)) {
            *out = bin.im * T::half();
        }
        Ok(())
    }
}

impl<T: DctNum> Dst6And7<T> for Dst6And7ConvertToFft<T> {}

impl<T> Length for Dst6And7ConvertToFft<T> {
    fn len(&self) -> usize {
        self.0.len / 2
    }
}

impl<T> RequiredScratch for Dst6And7ConvertToFft<T> {
    fn get_scratch_len(&self) -> usize {
        self.0.scratch_len
    }
}
