//! In-place real transforms with the execution resource bound at setup.
#![forbid(unsafe_code)]

use crate::{FftNum, RealFft, TransformError};
use num_complex::Complex;
use num_traits::Float;

/// A mutable resource for one even-length real FFT in either direction.
///
/// For N real samples, each conjugate pair of frequencies needs only
/// one complex bin. DC and Nyquist are their own conjugates, giving
/// N/2 + 1 bins in order of increasing frequency. In the time domain,
/// slot k holds samples 2k and 2k + 1 in its real and imaginary parts.
/// The last slot is unused until analysis produces Nyquist.
///
/// Neither transform normalizes. A round trip multiplies the signal by N.
/// Implementations provide their own scratch and may borrow a device.
/// See [`PackedRealPlan`] for the software adapter.
pub trait PackedRealFft<T: FftNum = f32> {
    /// A validation or execution error, including device failures.
    type Error;

    /// Exact number of complex slots for either direction, including Nyquist.
    fn bins_len(&self) -> usize;

    /// Replace adjacent sample pairs with the nonnegative spectrum,
    /// ignoring the final input slot. DC and Nyquist have zero imaginary parts.
    ///
    /// # Errors
    ///
    /// Reject a length other than [`Self::bins_len`] before mutation.
    /// Execution errors may leave the block partially transformed.
    fn forward_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error>;

    /// Replace a spectrum with adjacent sample pairs and clear the last
    /// slot. Ignore the imaginary components at DC and Nyquist.
    ///
    /// # Errors
    ///
    /// Reject a length other than [`Self::bins_len`] before mutation.
    /// Execution errors may leave the block partially transformed.
    fn inverse_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error>;
}

impl<T: FftNum, F: PackedRealFft<T> + ?Sized> PackedRealFft<T> for &mut F {
    type Error = F::Error;

    fn bins_len(&self) -> usize {
        (**self).bins_len()
    }

    fn forward_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error> {
        (**self).forward_packed(bins)
    }

    fn inverse_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error> {
        (**self).inverse_packed(bins)
    }
}

/// A [`RealFft`] and the caller-owned scratch reused by both directions.
///
/// ```
/// use wavegraph_fft::{PackedRealFft, PackedRealPlan, RealFft, num_complex::Complex32};
///
/// let mut roots = [Complex32::default(); 4];
/// let plan = RealFft::new(8, &mut roots)?;
/// let mut fft = PackedRealPlan::new(plan, &mut [])?;
/// let mut bins = [Complex32::default(); 5];
/// bins[0].re = 1.0;
/// fft.forward_packed(&mut bins)?;
/// assert!(bins.iter().all(|z| *z == Complex32::new(1., 0.)));
/// fft.inverse_packed(&mut bins)?;
/// assert_eq!(bins[0].re, 8.0);
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct PackedRealPlan<'a, T: FftNum> {
    plan: RealFft<'a, T>,
    scratch: &'a mut [Complex<T>],
}

impl<'a, T: FftNum + Float> PackedRealPlan<'a, T> {
    /// Bind a plan to its scratch. Borrowed radix-2 plans accept `&mut []`.
    ///
    /// # Errors
    ///
    /// Returns [`TransformError::InsufficientScratch`] if the slice is
    /// shorter than [`RealFft::get_scratch_len`].
    pub fn new(
        plan: RealFft<'a, T>,
        scratch: &'a mut [Complex<T>],
    ) -> Result<Self, TransformError> {
        if scratch.len() < plan.get_scratch_len() {
            return Err(TransformError::InsufficientScratch);
        }
        Ok(Self { plan, scratch })
    }
}

impl<T: FftNum + Float> PackedRealFft<T> for PackedRealPlan<'_, T> {
    type Error = TransformError;

    fn bins_len(&self) -> usize {
        self.plan.bins_len()
    }

    fn forward_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error> {
        self.plan.forward_packed(bins, self.scratch)
    }

    fn inverse_packed(&mut self, bins: &mut [Complex<T>]) -> Result<(), Self::Error> {
        self.plan.inverse_packed(bins, self.scratch)
    }
}
