//! DCT-I and DST-I via even and odd extensions of a real signal.

use core::fmt;
use num_complex::Complex;

use crate::dct::{
    Dct1, DctNum, Dst1, RequiredScratch, array_utils::into_complex_mut, checked_scratch,
};
use crate::{FftDirection, Length, SharedFft, TransformError};

/// All the FFT reductions use a single forward transform. They store
/// the input block and its scratch consecutively in the caller's buffer.
pub(super) struct InnerFft<T> {
    pub(super) fft: SharedFft<T>,
    pub(super) len: usize,
    pub(super) scratch_len: usize,
}

impl<T: DctNum> InnerFft<T> {
    pub(super) fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        if fft.fft_direction() != FftDirection::Forward {
            return Err(TransformError::InvalidDirection);
        }
        let len = fft.len();
        let scratch_len = crate::dct::fft_storage::<T>(len, fft.get_inplace_scratch_len())?;
        Ok(Self {
            fft,
            len,
            scratch_len,
        })
    }

    pub(super) fn split<'a>(
        &self,
        scratch: &'a mut [T],
    ) -> (&'a mut [Complex<T>], &'a mut [Complex<T>]) {
        into_complex_mut(scratch).split_at_mut(self.len)
    }
}

impl<T> fmt::Debug for InnerFft<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InnerFft")
            .field("len", &self.len)
            .field("scratch_len", &self.scratch_len)
            .finish_non_exhaustive()
    }
}

/// DCT-I of length N using the even extension of length 2(N - 1).
#[derive(Debug)]
pub struct Dct1ConvertToFft<T>(InnerFft<T>);

impl<T: DctNum> Dct1ConvertToFft<T> {
    /// Builds a transform of length `fft.len() / 2 + 1`.
    ///
    /// # Errors
    ///
    /// Returns an error unless the FFT is forward, has positive even length, and
    /// its input and scratch fit in one slice of real scalars.
    pub fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        let inner = InnerFft::new(fft)?;
        if !inner.len.is_multiple_of(2) {
            return Err(TransformError::InvalidLength);
        }
        Ok(Self(inner))
    }
}

impl<T: DctNum> Dct1<T> for Dct1ConvertToFft<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "real-valued normalization by one half"
    )]
    fn process_dct1_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.0.split(scratch);

        // Mirror the interior samples about N - 1. The terms at j and
        // 2(N - 1) - j have conjugate phases, summing to 2 cos(pi j k/(N - 1)).
        let samples = buffer.iter().chain(buffer.iter().rev().skip(1));
        for (cell, &sample) in block.iter_mut().zip(samples) {
            *cell = Complex::from(sample);
        }
        self.0.fft.process_with_scratch(block, work)?;

        // Divide by two to give each unpaired endpoint its half weight.
        for (out, bin) in buffer.iter_mut().zip(block) {
            *out = bin.re * T::half();
        }
        Ok(())
    }
}

impl<T> Length for Dct1ConvertToFft<T> {
    fn len(&self) -> usize {
        (self.0.len / 2)
            .checked_add(1)
            .expect("a half length has room for an endpoint")
    }
}

impl<T> RequiredScratch for Dct1ConvertToFft<T> {
    fn get_scratch_len(&self) -> usize {
        self.0.scratch_len
    }
}

/// DST-I of length N using the odd extension of length 2(N + 1).
#[derive(Debug)]
pub struct Dst1ConvertToFft<T>(InnerFft<T>);

impl<T: DctNum> Dst1ConvertToFft<T> {
    /// Builds a transform of length `fft.len() / 2 - 1`.
    ///
    /// # Errors
    ///
    /// Returns an error unless the FFT is forward, has even length at least four,
    /// and its input and scratch fit in one slice of real scalars.
    pub fn new(fft: SharedFft<T>) -> Result<Self, TransformError> {
        let inner = InnerFft::new(fft)?;
        if inner.len < 4 || !inner.len.is_multiple_of(2) {
            return Err(TransformError::InvalidLength);
        }
        Ok(Self(inner))
    }
}

impl<T: DctNum> Dst1<T> for Dst1ConvertToFft<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "real sample reflection and normalization"
    )]
    fn process_dst1_with_scratch(
        &self,
        buffer: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        let scratch = checked_scratch(self.len(), self.get_scratch_len(), buffer, scratch)?;
        let (block, work) = self.0.split(scratch);

        // The odd extension [0, x, 0, -reverse(x)] vanishes at its two
        // reflection points. Scratch can still contain a previous spectrum.
        let (first, second) = block.split_at_mut(self.0.len / 2);
        first[0] = Complex::from(T::zero());
        second[0] = Complex::from(T::zero());
        for ((a, b), &sample) in first[1..]
            .iter_mut()
            .zip(second.iter_mut().rev())
            .zip(buffer.iter())
        {
            *a = Complex::from(sample);
            *b = Complex::from(-sample);
        }
        self.0.fft.process_with_scratch(block, work)?;

        // At negative frequency -(k+1), the reflected pair contributes
        // exp(i theta) - exp(-i theta) = 2i sin(theta).
        for (out, bin) in buffer.iter_mut().zip(block.iter().rev()) {
            *out = bin.im * T::half();
        }
        Ok(())
    }
}

impl<T> Length for Dst1ConvertToFft<T> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the FFT length is at least four"
    )]
    fn len(&self) -> usize {
        self.0.len / 2 - 1
    }
}

impl<T> RequiredScratch for Dst1ConvertToFft<T> {
    fn get_scratch_len(&self) -> usize {
        self.0.scratch_len
    }
}
