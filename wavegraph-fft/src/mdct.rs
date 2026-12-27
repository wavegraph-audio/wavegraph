//! Modified discrete cosine transform (MDCT) and overlap-add synthesis.
//!
//! The transform advances by N samples, with N positive and even. Each
//! analysis consumes the previous and current blocks, a frame of 2N samples.
//! The window w weights each sample `x[n]` before projection onto N cosines.
//!
//! ```text
//! X[k] = sum_{n=0}^{2N-1} x[n] w[n] cos(pi/N (n + 1/2 + N/2)(k + 1/2))
//! ```
//!
//! One frame alone cannot recover all 2N inputs. Adjacent frames share
//! N samples. Adding their synthesis outputs in the shared block cancels
//! the reflected samples introduced by folding. For unit gain, use the
//! same symmetric, [normalized window](window_fn) in both directions.
//! To reconstruct the first and last blocks, include a block of zeros at
//! each end before analysis.
//!
//! # Borrow a transform and window
//!
//! An eight-bin MDCT reduces to an eight-point DCT-IV, which in turn
//! uses one four-point complex FFT. Initialize the rotations and window
//! once. The same plan and scratch can serve both directions.
//!
//! ```
//! use wavegraph_fft::{
//!     FftDirection,
//!     algorithm::butterflies::Butterfly4,
//!     dct::Dct4ViaFft,
//!     mdct::{Mdct, MdctViaDct4, window_fn::Window},
//!     num_complex::Complex32,
//! };
//!
//! let fft = Butterfly4::<f32>::new(FftDirection::Forward);
//! let mut rotations = [Complex32::default(); 4];
//! let dct = Dct4ViaFft::new(&fft, &mut rotations)?;
//! let mut window = [0.0; 16];
//! Window::Sine.fill_invertible(&mut window);
//! let plan = MdctViaDct4::borrowed(&dct, &window)?;
//!
//! // One nonzero block appears first on the right, then on the left.
//! // Both contributions go into the same output block.
//! let input = [0.25; 8];
//! let mut output = [0.0; 8];
//! let mut bins = [0.0; 8];
//! let mut scratch = [0.0; 16];
//! plan.process_mdct_with_scratch(&[0.0; 8], &input, &mut bins, &mut scratch)?;
//! plan.process_imdct_with_scratch(&bins, &mut [0.0; 8], &mut output, &mut scratch)?;
//! plan.process_mdct_with_scratch(&input, &[0.0; 8], &mut bins, &mut scratch)?;
//! plan.process_imdct_with_scratch(&bins, &mut output, &mut [0.0; 8], &mut scratch)?;
//! assert!(output.iter().all(|x| (*x - 0.25).abs() < 1e-5));
//! # Ok::<(), wavegraph_fft::TransformError>(())
//! ```
//!
//! See Princen, Johnson, and Bradley, *Subband/Transform Coding Using
//! Filter Bank Designs Based on Time Domain Aliasing Cancellation*,
//! ICASSP 1987, pp. 2161-2164.

#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{fmt, ops::Deref};

use crate::{
    Length, TransformError,
    dct::{Dct4, DctNum, RequiredScratch},
};

mod inverse;
pub mod window_fn;

pub use inverse::{fill_fft_roots, fill_imdct_rotations, imdct_with_scratch, try_imdct_with_fft};

/// Analysis and synthesis of half-overlapping blocks. The length counts
/// coefficients, which is also the number of samples in one block.
pub trait Mdct<T: DctNum>: RequiredScratch + Length {
    /// Writes N coefficients to `output`, preserving both input blocks.
    ///
    /// # Errors
    ///
    /// Returns an error if any block has a length other than N or if `scratch`
    /// contains fewer than [`RequiredScratch::get_scratch_len`] samples.
    fn process_mdct_with_scratch(
        &self,
        input_a: &[T],
        input_b: &[T],
        output: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError>;

    /// Adds the synthesis of N coefficients to two consecutive blocks.
    /// Zero each output block before its first contribution only.
    ///
    /// # Errors
    ///
    /// Returns an error if any block has a length other than N or if `scratch`
    /// contains fewer than [`RequiredScratch::get_scratch_len`] samples.
    fn process_imdct_with_scratch(
        &self,
        input: &[T],
        output_a: &mut [T],
        output_b: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError>;
}

/// Windowed MDCT using one N-point DCT-IV for either direction.
///
/// The plan can borrow both the transform and the window. With `alloc`,
/// a planner can instead share a DCT-IV between different owned windows.
/// Both forms reuse N real scratch values plus the DCT-IV workspace.
#[derive(Clone, Copy)]
pub struct MdctViaDct4<D, W> {
    dct: D,
    window: W,
    len: usize,
    scratch_len: usize,
}

impl<D, W> fmt::Debug for MdctViaDct4<D, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MdctViaDct4")
            .field("len", &self.len)
            .field("scratch_len", &self.scratch_len)
            .finish_non_exhaustive()
    }
}

impl<D, W> MdctViaDct4<D, W>
where
    D: Deref,
    D::Target: Length + RequiredScratch,
{
    fn build<T>(dct: D, window: W) -> Result<Self, TransformError>
    where
        W: AsRef<[T]>,
    {
        let len = dct.len();
        if window.as_ref().len() != window_len::<T>(len)? {
            return Err(TransformError::LengthMismatch);
        }

        // Synthesis must keep its input intact for the caller. Reserve
        // one coefficient block ahead of the inner transform's scratch.
        let scratch_len = scratch_len::<T>(len, dct.get_scratch_len())?;
        Ok(Self {
            dct,
            window,
            len,
            scratch_len,
        })
    }
}

pub(crate) fn window_len<T>(len: usize) -> Result<usize, TransformError> {
    if len == 0 || !len.is_multiple_of(2) {
        return Err(TransformError::InvalidLength);
    }
    crate::dct::storage::<T>(len.checked_mul(2).ok_or(TransformError::SizeOverflow)?)
}

fn scratch_len<T>(len: usize, inner: usize) -> Result<usize, TransformError> {
    crate::dct::storage::<T>(len.checked_add(inner).ok_or(TransformError::SizeOverflow)?)
}

impl<'a, T: DctNum, D: Dct4<T> + ?Sized> MdctViaDct4<&'a D, &'a [T]> {
    /// Borrows a DCT-IV and a caller-provided window without allocating.
    ///
    /// # Errors
    ///
    /// Returns an error unless the DCT-IV length N is positive and even, the window
    /// contains 2N values, and the scratch length fits in `usize`.
    pub fn borrowed(dct: &'a D, window: &'a [T]) -> Result<Self, TransformError> {
        Self::build(dct, window)
    }
}

#[cfg(feature = "alloc")]
impl<T: DctNum> MdctViaDct4<Arc<dyn Dct4<T> + Send + Sync>, Box<[T]>> {
    /// Builds an owned window by passing the frame length 2N to `window_fn`.
    /// Each plan retains its own window even if it shares the DCT-IV.
    ///
    /// # Errors
    ///
    /// Returns an error unless the DCT-IV length N is positive and even, the callback
    /// returns 2N values, and both window and scratch lengths fit in `usize`.
    pub fn new(
        dct: Arc<dyn Dct4<T> + Send + Sync>,
        window_fn: impl FnOnce(usize) -> Result<Vec<T>, TransformError>,
    ) -> Result<Self, TransformError> {
        let window = window_fn(window_len::<T>(dct.len())?)?;
        Self::build(dct, window.into_boxed_slice())
    }
}

impl<D, W> Length for MdctViaDct4<D, W> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<D, W> RequiredScratch for MdctViaDct4<D, W> {
    fn get_scratch_len(&self) -> usize {
        self.scratch_len
    }
}

impl<D, W> MdctViaDct4<D, W> {
    // Check every length before touching either caller-owned output.
    fn check<T>(&self, a: &[T], b: &[T], c: &[T], scratch: &[T]) -> Result<(), TransformError> {
        if [a.len(), b.len(), c.len()] != [self.len; 3] {
            return Err(TransformError::LengthMismatch);
        }
        if scratch.len() < self.scratch_len {
            return Err(TransformError::InsufficientScratch);
        }
        Ok(())
    }
}

impl<T: DctNum, D, W> Mdct<T> for MdctViaDct4<D, W>
where
    D: Deref,
    D::Target: Dct4<T>,
    W: AsRef<[T]>,
{
    fn process_mdct_with_scratch(
        &self,
        input_a: &[T],
        input_b: &[T],
        output: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.check(input_a, input_b, output, scratch)?;

        fold(self.window.as_ref(), input_a, input_b, output);
        self.dct
            .process_dct4_with_scratch(output, &mut scratch[self.len..self.scratch_len])
    }

    fn process_imdct_with_scratch(
        &self,
        input: &[T],
        output_a: &mut [T],
        output_b: &mut [T],
        scratch: &mut [T],
    ) -> Result<(), TransformError> {
        self.check(input, output_a, output_b, scratch)?;

        // Synthesis applies the transpose of the analysis matrix. The
        // DCT-IV is symmetric, so apply the same transform to a copy.
        let (folded, work) = scratch[..self.scratch_len].split_at_mut(self.len);
        folded.copy_from_slice(input);
        self.dct.process_dct4_with_scratch(folded, work)?;

        overlap(self.window.as_ref(), folded, output_a, output_b);
        Ok(())
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "four equal quarters of the checked window bound every index"
)]
pub(crate) fn fold<T: DctNum>(window: &[T], input_a: &[T], input_b: &[T], output: &mut [T]) {
    // Let A, B, C, D denote the four consecutive quarters of w*x.
    // The DCT-IV basis at index j = n + N/2 is even about -1/2
    // and changes sign after a shift of 2N. Reflecting j about
    // N - 1/2 therefore negates the basis as well.
    let half = output.len() / 2;
    let (wa, wb) = window.split_at(output.len());
    let (low, high) = output.split_at_mut(half);

    // A maps directly to the upper half. B reflects onto A. C
    // reflects onto the lower half, and D shifts back by 2N.
    // Pair each quarter with its reversed neighbor as we window it.
    for i in 0..half {
        let reverse = half - 1 - i;
        low[i] = -input_b[reverse] * wb[reverse] - input_b[half + i] * wb[half + i];
        high[i] = input_a[i] * wa[i] - input_a[half + reverse] * wa[half + reverse];
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "four equal quarters of the checked window bound every index"
)]
pub(crate) fn overlap<T: DctNum>(
    window: &[T],
    folded: &[T],
    output_a: &mut [T],
    output_b: &mut [T],
) {
    // Transpose the fold by sending each value back to both contributing
    // indices with the original signs and window weights. Addition keeps
    // the opposite reflection from the neighboring frame for cancellation.
    let half = folded.len() / 2;
    let (low, high) = folded.split_at(half);
    let (wa, wb) = window.split_at(folded.len());
    for i in 0..half {
        let reverse = half - 1 - i;
        output_a[i] = output_a[i] + high[i] * wa[i];
        output_a[half + reverse] = output_a[half + reverse] - high[i] * wa[half + reverse];
        output_b[reverse] = output_b[reverse] - low[i] * wb[reverse];
        output_b[half + i] = output_b[half + i] - low[i] * wb[half + i];
    }
}

#[cfg(kani)]
#[kani::proof]
fn window_and_scratch_dimensions() {
    let n: usize = kani::any();
    let inner: usize = kani::any();
    let limit = isize::MAX as usize / 4;
    let frame = window_len::<f32>(n);
    let workspace = scratch_len::<f32>(n, inner);
    assert!(frame.is_ok() == (n >= 2 && n & 1 == 0 && n <= limit / 2));
    assert!(workspace.is_ok() == (n <= limit && inner <= limit - n));
    if let Ok(count) = frame {
        assert!(count == 2 * n);
    }
    if let Ok(count) = workspace {
        assert!(count == n + inner);
    }
    kani::cover!(
        frame.is_ok() && workspace.is_err(),
        "inner workspace too large"
    );
}
