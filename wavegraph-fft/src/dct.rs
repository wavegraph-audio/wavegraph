//! Discrete cosine transforms (DCT) for real samples.
//!
//! Each type chooses a different reflection at the two ends of a block.
//! A reflection about a sample gives an integer index. A reflection
//! between samples shifts the index by half a sample. The corresponding
//! sine transforms are available in [`crate::dst`].
//!
//! # Scaling
//!
//! For a block of length `N`, type II evaluates
//! `X[k] = sum_j x[j] cos(pi (j + 1/2) k / N)`. Type III transposes
//! this matrix and halves the contribution of bin zero. The resulting
//! gain is `N/2`, so multiply by `2/N` once to recover the samples.
//! Type IV uses half offsets at both ends and has the same gain when
//! applied twice. The other inverse pairs and their gains are
//!
//! | Types | Cosine | Sine |
//! |---|---|---|
//! | I and I | (N - 1)/2 | (N + 1)/2 |
//! | II and III, IV and IV | N/2 | N/2 |
//! | V and V, VI and VII | (N - 1/2)/2 | (N + 1/2)/2 |
//! | VIII and VIII | (N + 1/2)/2 | (N - 1/2)/2 |
//!
//! # Choosing a plan
//!
//! With `alloc`, `DctPlanner` selects the kernels and reuses inner FFTs.
//! Without an allocator, use the fixed [butterflies](algorithm::type2and3_butterflies)
//! or build a [`Dct4ViaFft`] from a borrowed FFT. The scratch length
//! counts real samples. Each call processes exactly one block. An invalid
//! block or short workspace leaves both slices untouched. The planner returns
//! shareable plans. Borrowed plans inherit the thread safety of the FFT
//! they borrow, so a thread-local implementation works without locking.
//!
//! ```
//! use wavegraph_fft::dct::{Dct2, Dct3, algorithm::type2and3_butterflies::Type2And3Butterfly4};
//!
//! let plan = Type2And3Butterfly4::<f32>::new();
//! let mut block = [1.0; 4];
//! plan.process_dct2_with_scratch(&mut block, &mut [])?;
//! assert_eq!(block, [4.0, 0.0, 0.0, 0.0]);
//! plan.process_dct3_with_scratch(&mut block, &mut [])?;
//! assert_eq!(block, [2.0; 4]);
//! # Ok::<(), wavegraph_fft::TransformError>(())
//! ```
//!
//! Adapted from [RustDCT 0.7.1](https://github.com/ejmahler/rust_dct/tree/f13431b2adefe172f38f9dbbde51f2e86a0b6f2c)
//! by Elliott Mahler and contributors. The transforms use WaveGraph's FFT
//! plans, twiddle generation, and feature selection.

use crate::{FftNum, Length, TransformError};
use num_traits::{Float, FloatConst};

/// Real floating-point samples used by the cosine and sine kernels.
pub trait DctNum: FftNum + Float + FloatConst {
    /// Half weight for an endpoint shared by two reflected blocks.
    #[must_use]
    fn half() -> Self {
        Self::two().recip()
    }

    /// Scale for combining a pair of reflected samples.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "two is exact in both floating-point formats"
    )]
    fn two() -> Self {
        Self::one() + Self::one()
    }
}

impl<T: FftNum + Float + FloatConst> DctNum for T {}

/// Storage required by a single real transform.
pub trait RequiredScratch {
    /// Minimum number of real values. Contents need no initialization
    /// beyond being valid samples and may be overwritten on each call.
    fn get_scratch_len(&self) -> usize;
}

macro_rules! transform {
    ($name:ident, $label:literal, $process:ident, $with_scratch:ident) => {
        #[doc = concat!($label, " with the scaling described in [the module](crate::dct).")]
        pub trait $name<T: DctNum>: RequiredScratch + Length {
            /// Transforms one block in place, allocating scratch as needed.
            ///
            /// # Errors
            ///
            /// Rejects a mismatched block or unrepresentable workspace.
            #[cfg(feature = "alloc")]
            fn $process(&self, buffer: &mut [T]) -> Result<(), TransformError> {
                if buffer.len() != self.len() {
                    return Err(TransformError::LengthMismatch);
                }
                let required = storage::<T>(self.get_scratch_len())?;
                self.$with_scratch(buffer, &mut vec![T::zero(); required])
            }

            /// Transforms one block using caller-provided scratch.
            ///
            /// # Errors
            ///
            /// Returns an error on a block of the wrong length or too little scratch.
            fn $with_scratch(
                &self,
                buffer: &mut [T],
                scratch: &mut [T],
            ) -> Result<(), TransformError>;
        }
    };
}

transform!(Dct1, "DCT-I", process_dct1, process_dct1_with_scratch);
transform!(Dct2, "DCT-II", process_dct2, process_dct2_with_scratch);
transform!(Dct3, "DCT-III", process_dct3, process_dct3_with_scratch);
transform!(Dct4, "DCT-IV", process_dct4, process_dct4_with_scratch);
transform!(Dct5, "DCT-V", process_dct5, process_dct5_with_scratch);
transform!(Dct6, "DCT-VI", process_dct6, process_dct6_with_scratch);
transform!(Dct7, "DCT-VII", process_dct7, process_dct7_with_scratch);
transform!(Dct8, "DCT-VIII", process_dct8, process_dct8_with_scratch);

transform!(Dst1, "DST-I", process_dst1, process_dst1_with_scratch);
transform!(Dst2, "DST-II", process_dst2, process_dst2_with_scratch);
transform!(Dst3, "DST-III", process_dst3, process_dst3_with_scratch);
transform!(Dst4, "DST-IV", process_dst4, process_dst4_with_scratch);
transform!(Dst5, "DST-V", process_dst5, process_dst5_with_scratch);
transform!(Dst6, "DST-VI", process_dst6, process_dst6_with_scratch);
transform!(Dst7, "DST-VII", process_dst7, process_dst7_with_scratch);
transform!(Dst8, "DST-VIII", process_dst8, process_dst8_with_scratch);

/// One shared plan for types II and III in either basis.
pub trait TransformType2And3<T: DctNum>: Dct2<T> + Dct3<T> + Dst2<T> + Dst3<T> {}
/// One shared plan for type IV in either basis.
pub trait TransformType4<T: DctNum>: Dct4<T> + Dst4<T> {}
/// One shared plan for the cosine VI/VII inverse pair.
pub trait Dct6And7<T: DctNum>: Dct6<T> + Dct7<T> {}
/// One shared plan for the sine VI/VII inverse pair.
pub trait Dst6And7<T: DctNum>: Dst6<T> + Dst7<T> {}

// A length in scalar values may fit in usize while its byte count exceeds
// the largest Rust slice. Check both before allocating or publishing a plan.
pub(crate) fn storage<T>(len: usize) -> Result<usize, TransformError> {
    core::alloc::Layout::array::<T>(len).map_err(|_| TransformError::SizeOverflow)?;
    Ok(len)
}

// One complex FFT block and its workspace share a real-valued buffer.
fn fft_storage<T>(len: usize, scratch: usize) -> Result<usize, TransformError> {
    if len == 0 {
        return Err(TransformError::InvalidLength);
    }
    let total = len
        .checked_add(scratch)
        .and_then(|n| n.checked_mul(2))
        .ok_or(TransformError::SizeOverflow)?;
    storage::<T>(total)
}

// Each reduction samples its twiddles on an integer grid. A grid of
// 'factor' subdivisions per sample must fit before computing any angles.
fn period(len: usize, factor: usize) -> Result<usize, TransformError> {
    len.checked_mul(factor).ok_or(TransformError::SizeOverflow)
}

fn checked_scratch<'a, T>(
    len: usize,
    required: usize,
    block: &[T],
    scratch: &'a mut [T],
) -> Result<&'a mut [T], TransformError> {
    if block.len() != len {
        return Err(TransformError::LengthMismatch);
    }
    scratch
        .get_mut(..required)
        .ok_or(TransformError::InsufficientScratch)
}

pub mod algorithm;
pub(crate) mod borrowed;
pub mod fixed;
pub use borrowed::Dct4ViaFft;

#[cfg(feature = "alloc")]
mod direct;
#[cfg(feature = "alloc")]
mod plan;
#[cfg(feature = "alloc")]
pub use plan::DctPlanner;

use crate::array_utils;

mod twiddles {
    use super::DctNum;
    use crate::{FftDirection, twiddles::compute_twiddle};
    use num_complex::Complex;

    pub(super) fn single_twiddle<T: DctNum>(k: usize, period: usize) -> Complex<T> {
        compute_twiddle(k, period, FftDirection::Forward)
    }

    pub(super) fn single_twiddle_re<T: DctNum>(k: usize, period: usize) -> T {
        single_twiddle(k, period).re
    }
}

#[cfg(kani)]
mod proofs;
