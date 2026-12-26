//! The transform interface shared by fixed kernels and planned FFTs.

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
/// A zero-length transform does no work.
pub trait Fft<T: FftNum>: Length + Direction + Sync + Send {
    #[cfg(feature = "alloc")]
    /// Transforms a batch in place, allocating temporary storage as needed.
    /// Use [`Self::process_with_scratch`] to reuse that storage.
    ///
    /// # Panics
    ///
    /// Panics if the batch ends with a partial block.
    fn process(&self, buffer: &mut [Complex<T>]) {
        let mut scratch = vec![Complex::zero(); self.get_inplace_scratch_len()];
        self.process_with_scratch(buffer, &mut scratch);
    }

    /// Replaces each block of input samples with its transform.
    ///
    /// # Panics
    ///
    /// Panics on a partial block or if `scratch` is shorter than
    /// [`Self::get_inplace_scratch_len`].
    fn process_with_scratch(&self, buffer: &mut [Complex<T>], scratch: &mut [Complex<T>]);

    /// Writes the result to `output`. The kernel may overwrite `input`
    /// to reduce its scratch requirements.
    ///
    /// # Panics
    ///
    /// For a nonzero transform, panics on unequal buffer lengths, a partial
    /// block, or less scratch than [`Self::get_outofplace_scratch_len`].
    fn process_outofplace_with_scratch(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    );

    /// Writes the result to `output` while preserving `input`.
    ///
    /// # Panics
    ///
    /// For a nonzero transform, panics on unequal buffer lengths, a partial
    /// block, or less scratch than [`Self::get_immutable_scratch_len`].
    fn process_immutable_with_scratch(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    );

    /// Minimum scratch length for [`Self::process_with_scratch`].
    fn get_inplace_scratch_len(&self) -> usize;

    /// Minimum scratch length for [`Self::process_outofplace_with_scratch`].
    fn get_outofplace_scratch_len(&self) -> usize;

    /// Minimum scratch length for [`Self::process_immutable_with_scratch`].
    fn get_immutable_scratch_len(&self) -> usize;
}
