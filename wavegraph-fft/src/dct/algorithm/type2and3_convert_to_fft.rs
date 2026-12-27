//! Types II and III use one complex FFT for each real block.
//! The permutation and phase correction follow J. Makhoul, "A Fast
//! Cosine Transform in One and Two Dimensions" (1980), section II.

use alloc::boxed::Box;
use num_complex::Complex;

use super::type1_convert_to_fft::InnerFft;
use crate::dct::{
    Dct2, Dct3, DctNum, Dst2, Dst3, RequiredScratch, TransformType2And3, checked_scratch, twiddles,
};
use crate::{Length, SharedFft, TransformError};

/// DCT-II, DST-II, DCT-III, and DST-III via a forward FFT of the same length.
#[derive(Debug)]
pub struct Type2And3ConvertToFft<T> {
    inner: InnerFft<T>,
    twiddles: Box<[Complex<T>]>,
}

impl<T: DctNum> Type2And3ConvertToFft<T> {
    /// Precomputes a half-sample delay for each frequency.
    ///
    /// # Errors
    ///
    /// Returns an error if the FFT is empty or inverse, or the length calculations
    /// exceed the target's address space.
    pub fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        let inner = InnerFft::new(fft)?;
        // In the DCT-II basis cos(pi (j + 1/2) k/N), the half-sample
        // term corresponds to a rotation by -2 pi k/(4N).
        let period = crate::dct::period(inner.len, 4)?;
        let twiddles = (0..inner.len)
            .map(|k| twiddles::single_twiddle(k, period))
            .collect();
        Ok(Self { inner, twiddles })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "phase rotations and signs use floating-point samples"
    )]
    fn type2<const SINE: bool>(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.inner.split(scratch);

        // In the FFT, j=2m maps to m and j=2m+1 maps to N-1-m.
        // After the half-sample rotation their angles have opposite
        // signs but equal cosine to the desired DCT-II basis functions.
        let (evens, odds) = block.split_at_mut(self.len().div_ceil(2));
        for (cell, &x) in evens.iter_mut().zip(buffer.iter().step_by(2)) {
            *cell = Complex::from(x);
        }
        // sin(pi (j+1/2)(k+1)/N) = (-1)^j cos(pi (j+1/2)(N-1-k)/N).
        // Thus DST-II also negates odd inputs and reverses the bins.
        for (cell, &x) in odds.iter_mut().rev().zip(buffer.iter().skip(1).step_by(2)) {
            *cell = Complex::from(if SINE { -x } else { x });
        }
        self.inner.fft.process_with_scratch(block, work)?;

        // Multiplying by the delay before taking the real part includes
        // the sine component of each uncorrected FFT bin.
        let bins = block
            .iter()
            .zip(&self.twiddles)
            .map(|(&bin, &w)| (bin * w).re);
        if SINE {
            for (out, sample) in buffer.iter_mut().rev().zip(bins) {
                *out = sample;
            }
        } else {
            for (out, sample) in buffer.iter_mut().zip(bins) {
                *out = sample;
            }
        }
        Ok(())
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "paired bin indices lie in 1..N and remaining arithmetic is floating point"
    )]
    fn type3<const SINE: bool>(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.inner.split(scratch);

        // Transpose the type-II permutation and rotation. For the sine
        // transform the reversed output order becomes reversed input.
        let n = self.len();
        let coefficient = |k| buffer[if SINE { n - 1 - k } else { k }];
        block[0] = Complex::from(coefficient(0) * T::half());

        // Pair k with N-k so the two rotated complex numbers are
        // conjugates. Each contributes half of the desired real sum,
        // while the unpaired DC coefficient keeps its half weight.
        for (k, (cell, &w)) in block.iter_mut().zip(&self.twiddles).enumerate().skip(1) {
            let pair = Complex::new(coefficient(k), coefficient(n - k));
            *cell = pair * w * T::half();
        }
        self.inner.fft.process_with_scratch(block, work)?;

        // Undo the even/odd permutation, including the signs for DST-III.
        let (evens, odds) = block.split_at(n.div_ceil(2));
        for (out, bin) in buffer.iter_mut().step_by(2).zip(evens) {
            *out = bin.re;
        }
        for (out, bin) in buffer.iter_mut().skip(1).step_by(2).zip(odds.iter().rev()) {
            *out = if SINE { -bin.re } else { bin.re };
        }
        Ok(())
    }
}

impl<T: DctNum> Dct2<T> for Type2And3ConvertToFft<T> {
    fn process_dct2_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.type2::<false>(buffer, scratch)
    }
}

impl<T: DctNum> Dst2<T> for Type2And3ConvertToFft<T> {
    fn process_dst2_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.type2::<true>(buffer, scratch)
    }
}

impl<T: DctNum> Dct3<T> for Type2And3ConvertToFft<T> {
    fn process_dct3_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.type3::<false>(buffer, scratch)
    }
}

impl<T: DctNum> Dst3<T> for Type2And3ConvertToFft<T> {
    fn process_dst3_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.type3::<true>(buffer, scratch)
    }
}

impl<T: DctNum> TransformType2And3<T> for Type2And3ConvertToFft<T> {}

impl<T> Length for Type2And3ConvertToFft<T> {
    fn len(&self) -> usize {
        self.twiddles.len()
    }
}

impl<T> RequiredScratch for Type2And3ConvertToFft<T> {
    fn get_scratch_len(&self) -> usize {
        self.inner.scratch_len
    }
}
