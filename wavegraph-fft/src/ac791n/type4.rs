//! Route the middle step of a type-IV transform through one hardware FFT.
//! The software and hardware paths share all rotations and window folds.

use super::{ComplexFft, Engine, Error};
use crate::{Direction, FftDirection, Length, TransformError, dct::borrowed};
use num_complex::Complex32;

/// A length-`N` DCT-IV using one forward complex FFT of length `N/2`.
///
/// Applying it twice gives gain `N/2`. With the `mdct` feature the
/// same plan also transforms a window of `2N` samples into `N` bins.
#[derive(Clone, Copy, Debug)]
pub struct Dct4<'a, P> {
    fft: ComplexFft<P>,
    rotations: &'a [Complex32],
}

impl<P> Length for Dct4<'_, P> {
    fn len(&self) -> usize {
        self.rotations.len() << 1
    }
}

impl<'a, P: Copy> Dct4<'a, P> {
    /// Prepare the pre- and post-rotations.
    ///
    /// # Errors
    ///
    /// Rejects inverse FFTs and fewer than `fft.len()` rotation slots
    /// before modifying the table.
    pub fn new(fft: ComplexFft<P>, rotations: &'a mut [Complex32]) -> Result<Self, TransformError> {
        if fft.fft_direction() != FftDirection::Forward {
            return Err(TransformError::InvalidDirection);
        }
        let rotations = rotations
            .get_mut(..fft.len())
            .ok_or(TransformError::LengthMismatch)?;
        borrowed::fill_rotations(rotations)?;
        Ok(Self { fft, rotations })
    }

    /// Complex slots required per call, including for windowed transforms.
    #[must_use]
    pub fn get_scratch_len(&self) -> usize {
        self.rotations.len()
    }

    /// Transform a block in place using the scaling of [`crate::dct`].
    ///
    /// # Errors
    ///
    /// Returns [`Error`] for incorrect dimensions, bad input or a driver
    /// failure. The samples are replaced only after a successful job.
    pub fn dct4<E: Engine<P>>(
        &self,
        engine: &mut E,
        samples: &mut [f32],
        work: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if samples.len() != self.len() {
            return Err(Error::Length);
        }
        let work = work
            .get_mut(..self.get_scratch_len())
            .ok_or(Error::InsufficientScratch)?;

        // Fold reflected samples into the imaginary lanes before the FFT.
        // Its real and imaginary bins recover opposite ends of the output.
        borrowed::pack(self.rotations, samples, work);
        self.fft.process(engine, work)?;
        borrowed::unpack(self.rotations, work, samples);
        Ok(())
    }

    /// Analyze `2N` samples with a `2N` window into `N` coefficients.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] for invalid buffers, samples or driver failures.
    /// On a failed job, `bins` contains the folded input.
    #[cfg(feature = "mdct")]
    pub fn mdct<E: Engine<P>>(
        &self,
        engine: &mut E,
        window: &[f32],
        samples: &[f32],
        bins: &mut [f32],
        work: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if window.len() != self.len() << 1
            || samples.len() != window.len()
            || bins.len() != self.len()
        {
            return Err(Error::Length);
        }
        if work.len() < self.get_scratch_len() {
            return Err(Error::InsufficientScratch);
        }
        let (a, b) = samples.split_at(self.len());
        crate::mdct::fold(window, a, b, bins);
        self.dct4(engine, bins, work)
    }

    /// Consume `N` coefficients and add the windowed synthesis to `2N`
    /// output samples. Hops of `N` samples overlap by half a window.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] for invalid buffers, samples or driver failures.
    /// Neither the coefficients nor the overlap change on failure.
    #[cfg(feature = "mdct")]
    pub fn imdct<E: Engine<P>>(
        &self,
        engine: &mut E,
        window: &[f32],
        bins: &mut [f32],
        samples: &mut [f32],
        work: &mut [Complex32],
    ) -> Result<(), Error<E::Error>> {
        if window.len() != self.len() << 1 || samples.len() != window.len() {
            return Err(Error::Length);
        }
        self.dct4(engine, bins, work)?;
        let (a, b) = samples.split_at_mut(self.len());
        crate::mdct::overlap(window, bins, a, b);
        Ok(())
    }
}
