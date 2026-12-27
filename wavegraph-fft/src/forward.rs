//! Exclusive forward transforms for consumers that select the length per call.

use crate::{Fft, FftDirection, FftNum, TransformError};
use num_complex::Complex;

/// A mutable execution resource for single, unnormalized forward transforms.
///
/// The input and result are in natural order. The implementation supplies
/// any extra workspace. A resource may own an engine or borrow one for a
/// packet. It need not be shareable across threads.
pub trait ForwardFft<T: FftNum = f32> {
    /// Includes any device failure, such as a timeout.
    type Error;

    /// Whether this resource is configured for exactly `len` complex values.
    /// Support for one block does not imply support for batches.
    fn supports(&self, len: usize) -> bool;

    /// Replace a single time-domain block with its spectrum.
    ///
    /// # Errors
    ///
    /// Reject an unsupported length before mutation. Execution failures
    /// may leave `block` partially transformed.
    fn forward(&mut self, block: &mut [Complex<T>]) -> Result<(), Self::Error>;
}

impl<T: FftNum, F: ForwardFft<T> + ?Sized> ForwardFft<T> for &mut F {
    type Error = F::Error;

    fn supports(&self, len: usize) -> bool {
        (**self).supports(len)
    }

    fn forward(&mut self, block: &mut [Complex<T>]) -> Result<(), Self::Error> {
        (**self).forward(block)
    }
}

/// Adapt immutable software plans to a mutable resource. The caller
/// supplies one scratch area shared across all lengths and calls. The
/// plans may be concrete kernels or the shared plans of a planner.
///
/// ```
/// use wavegraph_fft::{algorithm::Radix2, FftDirection, ForwardFft, ForwardPlans, num_complex::Complex32};
/// let mut roots = [Complex32::default(); 4];
/// let plans = [Radix2::new(8, FftDirection::Forward, &mut roots)?];
/// let mut fft = ForwardPlans::new(&plans, &mut [])?;
/// let mut block = [Complex32::new(1., 0.); 8];
/// fft.forward(&mut block)?;
/// assert_eq!(block[0].re, 8.);
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ForwardPlans<'a, T, F> {
    plans: &'a [F],
    scratch: &'a mut [Complex<T>],
}

impl<'a, T: FftNum, F: Fft<T>> ForwardPlans<'a, T, F> {
    /// Bind plans at setup. For duplicate lengths the first plan wins.
    ///
    /// # Errors
    ///
    /// Reject inverse plans, empty transforms or insufficient scratch.
    pub fn new(plans: &'a [F], scratch: &'a mut [Complex<T>]) -> Result<Self, TransformError> {
        for plan in plans {
            if plan.fft_direction() != FftDirection::Forward {
                return Err(TransformError::InvalidDirection);
            }
            let width = plan.len();
            if width == 0 {
                return Err(TransformError::InvalidLength);
            }
            if plan.get_inplace_scratch_len() > scratch.len() {
                return Err(TransformError::InsufficientScratch);
            }
        }
        Ok(Self { plans, scratch })
    }
}

impl<T: FftNum, F: Fft<T>> ForwardFft<T> for ForwardPlans<'_, T, F> {
    type Error = TransformError;

    fn supports(&self, len: usize) -> bool {
        self.plans.iter().any(|plan| plan.len() == len)
    }

    fn forward(&mut self, block: &mut [Complex<T>]) -> Result<(), Self::Error> {
        // A batch of shorter transforms would have different frequency bins.
        let plan = self
            .plans
            .iter()
            .find(|plan| plan.len() == block.len())
            .ok_or(TransformError::UnsupportedLength)?;
        plan.process_with_scratch(block, self.scratch)
    }
}
