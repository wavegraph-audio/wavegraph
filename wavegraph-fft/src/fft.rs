//! The transform interface shared by fixed kernels and planned FFTs.

use crate::TransformError;
#[cfg(feature = "alloc")]
use alloc::sync::Arc;
use core::fmt::{self, Debug, Display};
use num_complex::Complex;
#[cfg(feature = "alloc")]
use num_traits::Zero;
use num_traits::{FromPrimitive, Signed};

/// Arithmetic required by the kernels. Use `f32` or `f64` for transforms
/// whose twiddle factors need fractional values.
pub trait FftNum: Copy + FromPrimitive + Signed + Sync + Send + Debug + 'static {}

impl<T> FftNum for T where T: Copy + FromPrimitive + Signed + Sync + Send + Debug + 'static {}

/// Number of samples in a single transform.
pub trait Length {
    /// Returns the block length. For real FFTs this counts time samples.
    fn len(&self) -> usize;

    /// Returns `true` for a zero-length transform.
    ///
    /// ```
    /// use wavegraph_fft::{FftDirection, Length, algorithm::butterflies::Butterfly1};
    ///
    /// let identity = Butterfly1::<f32>::new(FftDirection::Forward);
    /// assert!(!identity.is_empty());
    /// ```
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Sign of the complex exponential in a Fourier transform.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FftDirection {
    /// Analyze time samples with a negative exponent.
    Forward,
    /// Synthesize time samples with a positive exponent.
    Inverse,
}

impl FftDirection {
    /// Returns the opposite direction.
    #[inline]
    #[must_use]
    pub fn opposite_direction(&self) -> Self {
        match self {
            Self::Forward => Self::Inverse,
            Self::Inverse => Self::Forward,
        }
    }
}

impl Display for FftDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forward => f.write_str("Forward"),
            Self::Inverse => f.write_str("Inverse"),
        }
    }
}

/// Direction of a transform.
pub trait Direction {
    /// Returns the direction selected when building this transform.
    fn fft_direction(&self) -> FftDirection;
}

/// A complex Fourier transform of a fixed length and direction.
///
/// A slice holds a batch of consecutive transforms. For a length `N > 0`,
/// each block of `N` samples produces `N` bins in frequency order. Neither
/// direction normalizes, so a forward and inverse pair scales by `N`.
///
/// Scratch lengths count **complex values** for a single block, independent
/// of batch size. Query the appropriate length for each operation. Some
/// kernels need no scratch, while a prime length can require more than
/// `N` values. Contents are unspecified after use. Serial calls can reuse
/// one buffer sized to the largest request, even across directions.
///
/// A zero-length transform ignores all buffers. A nonzero plan accepts
/// empty batches with sufficient scratch. Check the entire batch before
/// mutation, including matching output length, divisibility and scratch,
/// in that order. Implementations must keep length and scratch requirements
/// stable. Execution errors from nested kernels may leave partial results.
pub trait Fft<T: FftNum>: Length + Direction {
    #[cfg(feature = "alloc")]
    /// Transforms a batch in place, allocating temporary storage as needed.
    /// Use [`Self::process_with_scratch`] to reuse that storage.
    ///
    /// # Errors
    ///
    /// Rejects a partial block before allocation. Returns
    /// [`TransformError::SizeOverflow`] for an unrepresentable workspace.
    fn process(&self, buffer: &mut [Complex<T>]) -> Result<(), TransformError> {
        let width = self.len();
        if width == 0 || buffer.is_empty() {
            return Ok(());
        }
        // A malformed batch must not cause a large workspace allocation.
        if buffer.len() != width {
            crate::fft_helper::validate(width, buffer.len(), buffer.len(), 0, 0)?;
        }
        let required = self.get_inplace_scratch_len();
        core::alloc::Layout::array::<Complex<T>>(required)
            .map_err(|_| TransformError::SizeOverflow)?;
        let mut scratch = vec![Complex::zero(); required];
        self.process_with_scratch(buffer, &mut scratch)
    }

    /// Replaces each block of input samples with its transform.
    ///
    /// # Errors
    ///
    /// Returns an error on a partial block or if `scratch` is shorter than
    /// [`Self::get_inplace_scratch_len`].
    fn process_with_scratch(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError>;

    /// Writes the result to `output`. The kernel may overwrite `input`
    /// to reduce its scratch requirements.
    ///
    /// # Errors
    ///
    /// For a nonzero transform, returns an error on unequal buffer lengths, a partial
    /// block, or less scratch than [`Self::get_outofplace_scratch_len`].
    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError>;

    /// Writes the result to `output` while preserving `input`.
    ///
    /// # Errors
    ///
    /// For a nonzero transform, returns an error on unequal buffer lengths, a partial
    /// block, or less scratch than [`Self::get_immutable_scratch_len`].
    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError>;

    /// Minimum scratch length for [`Self::process_with_scratch`].
    fn get_inplace_scratch_len(&self) -> usize;

    /// Minimum scratch length for [`Self::process_outofplace_with_scratch`].
    fn get_outofplace_scratch_len(&self) -> usize;

    /// Minimum scratch length for [`Self::process_immutable_with_scratch`].
    fn get_immutable_scratch_len(&self) -> usize;
}

// The planners return their plans behind `Arc`. A shared plan is itself a
// plan, so it fits adapters such as `ForwardPlans`. Forward every method to
// keep the overrides of the underlying kernel.
#[cfg(feature = "alloc")]
impl<L: Length + ?Sized> Length for Arc<L> {
    #[inline]
    fn len(&self) -> usize {
        (**self).len()
    }

    #[inline]
    fn is_empty(&self) -> bool {
        (**self).is_empty()
    }
}

#[cfg(feature = "alloc")]
impl<D: Direction + ?Sized> Direction for Arc<D> {
    #[inline]
    fn fft_direction(&self) -> FftDirection {
        (**self).fft_direction()
    }
}

#[cfg(feature = "alloc")]
impl<T: FftNum, F: Fft<T> + ?Sized> Fft<T> for Arc<F> {
    #[inline]
    fn process(&self, buffer: &mut [Complex<T>]) -> Result<(), TransformError> {
        (**self).process(buffer)
    }

    #[inline]
    fn process_with_scratch(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        (**self).process_with_scratch(buffer, scratch)
    }

    #[inline]
    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        (**self).process_outofplace_with_scratch(input, output, scratch)
    }

    #[inline]
    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), TransformError> {
        (**self).process_immutable_with_scratch(input, output, scratch)
    }

    #[inline]
    fn get_inplace_scratch_len(&self) -> usize {
        (**self).get_inplace_scratch_len()
    }

    #[inline]
    fn get_outofplace_scratch_len(&self) -> usize {
        (**self).get_outofplace_scratch_len()
    }

    #[inline]
    fn get_immutable_scratch_len(&self) -> usize {
        (**self).get_immutable_scratch_len()
    }
}

#[cfg(all(test, feature = "alloc"))]
mod tests {
    use super::*;

    // Distinct answers show that each call reaches its counterpart,
    // including the defaulted methods that a kernel may override.
    struct Tagged;

    impl Length for Tagged {
        fn len(&self) -> usize {
            4
        }

        fn is_empty(&self) -> bool {
            true
        }
    }

    impl Direction for Tagged {
        fn fft_direction(&self) -> FftDirection {
            FftDirection::Inverse
        }
    }

    impl Fft<f32> for Tagged {
        fn process(&self, _: &mut [Complex<f32>]) -> Result<(), TransformError> {
            Err(TransformError::InvalidLength)
        }

        fn process_with_scratch(
            &self,
            _: &mut [Complex<f32>],
            _: &mut [Complex<f32>],
        ) -> Result<(), TransformError> {
            Err(TransformError::LengthMismatch)
        }

        fn process_outofplace_with_scratch(
            &self,
            _: &mut [Complex<f32>],
            _: &mut [Complex<f32>],
            _: &mut [Complex<f32>],
        ) -> Result<(), TransformError> {
            Err(TransformError::IncompleteBlock)
        }

        fn process_immutable_with_scratch(
            &self,
            _: &[Complex<f32>],
            _: &mut [Complex<f32>],
            _: &mut [Complex<f32>],
        ) -> Result<(), TransformError> {
            Err(TransformError::InsufficientScratch)
        }

        fn get_inplace_scratch_len(&self) -> usize {
            1
        }

        fn get_outofplace_scratch_len(&self) -> usize {
            2
        }

        fn get_immutable_scratch_len(&self) -> usize {
            3
        }
    }

    #[test]
    fn shared_plan_forwards_every_method() {
        let plan: Arc<dyn Fft<f32>> = Arc::new(Tagged);
        assert_eq!(Length::len(&plan), 4);
        assert!(Length::is_empty(&plan));
        assert_eq!(Direction::fft_direction(&plan), FftDirection::Inverse);
        assert_eq!(
            Fft::process(&plan, &mut []),
            Err(TransformError::InvalidLength)
        );
        assert_eq!(
            Fft::process_with_scratch(&plan, &mut [], &mut []),
            Err(TransformError::LengthMismatch)
        );
        assert_eq!(
            Fft::process_outofplace_with_scratch(&plan, &mut [], &mut [], &mut []),
            Err(TransformError::IncompleteBlock)
        );
        assert_eq!(
            Fft::process_immutable_with_scratch(&plan, &[], &mut [], &mut []),
            Err(TransformError::InsufficientScratch)
        );
        assert_eq!(Fft::get_inplace_scratch_len(&plan), 1);
        assert_eq!(Fft::get_outofplace_scratch_len(&plan), 2);
        assert_eq!(Fft::get_immutable_scratch_len(&plan), 3);
    }
}
