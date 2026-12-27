use alloc::{boxed::Box, sync::Arc};

use num_complex::Complex;
use num_traits::Zero;
use transpose;

use crate::array_utils;
use crate::{Direction, Fft, Length};
use crate::{FftDirection, common::FftNum, twiddles};

// The first pass leaves bin y of column x at x * height + y. The
// cross term in the DFT phase is x * y / len turns, so each bin needs
// the corresponding root of unity before the second pass.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "The checked length is width * height. The twiddle index x * y is strictly smaller."
)]
fn make_twiddles<T: FftNum>(
    len: usize,
    height: usize,
    direction: FftDirection,
) -> Box<[Complex<T>]> {
    let mut values = vec![Complex::zero(); len];
    for (x, column) in values.chunks_exact_mut(height).enumerate() {
        for (y, value) in column.iter_mut().enumerate() {
            *value = twiddles::compute_twiddle(x * y, len, direction);
        }
    }
    values.into_boxed_slice()
}

/// Implementation of the Mixed-Radix FFT algorithm
///
/// This algorithm factors a size n FFT into n1 * n2, computes several inner FFTs of size n1 and n2, then combines the
/// results to get the final answer
///
/// ~~~
/// // Computes a forward FFT of size 1200, using the Mixed-Radix Algorithm
/// use wavegraph_fft::algorithm::MixedRadix;
/// use wavegraph_fft::{Fft, FftPlanner};
/// use wavegraph_fft::num_complex::Complex;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; 1200];
///
/// // we need to find an n1 and n2 such that n1 * n2 == 1200
/// // n1 = 30 and n2 = 40 satisfies this
/// let mut planner = FftPlanner::new();
/// let inner_fft_n1 = planner.plan_fft_forward(30).expect("valid transform dimensions");
/// let inner_fft_n2 = planner.plan_fft_forward(40).expect("valid transform dimensions");
///
/// // the mixed radix FFT length will be inner_fft_n1.len() * inner_fft_n2.len() = 1200
/// let fft = MixedRadix::new(inner_fft_n1, inner_fft_n2).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct MixedRadix<T> {
    twiddles: Box<[Complex<T>]>,

    width_size_fft: Arc<dyn Fft<T> + Send + Sync>,
    width: usize,

    height_size_fft: Arc<dyn Fft<T> + Send + Sync>,
    height: usize,

    scratch: super::ScratchLengths,

    direction: FftDirection,
}

impl<T: FftNum> MixedRadix<T> {
    /// Combines two transforms into an FFT of length `width_fft.len() * height_fft.len()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the directions differ, either length is zero,
    /// or a required buffer length overflows.
    pub fn new(
        width_fft: Arc<dyn Fft<T> + Send + Sync>,
        height_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        if width_fft.fft_direction() != height_fft.fft_direction() {
            return Err(crate::TransformError::InvalidDirection);
        }

        let direction = width_fft.fft_direction();

        let width = width_fft.len();
        let height = height_fft.len();
        if width == 0 || height == 0 {
            return Err(crate::TransformError::InvalidLength);
        }

        let len = width
            .checked_mul(height)
            .ok_or(crate::TransformError::SizeOverflow)?;
        crate::plan::check_len::<T>(len)?;

        let scratch =
            super::ScratchLengths::for_passes(len, height_fft.as_ref(), width_fft.as_ref())?;
        let twiddles = make_twiddles(len, height, direction);

        Ok(Self {
            twiddles,

            width_size_fft: width_fft,
            width,

            height_size_fft: height_fft,
            height,

            scratch,

            direction,
        })
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Multiplying a sample by a twiddle factor uses complex floating-point arithmetic."
    )]
    fn apply_twiddles(&self, buffer: &mut [Complex<T>]) {
        for (element, twiddle) in buffer.iter_mut().zip(self.twiddles.iter()) {
            *element = *element * twiddle;
        }
    }

    fn perform_fft_inplace(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // SIX STEP FFT:
        let (scratch, inner_scratch) = scratch.split_at_mut(self.len());

        // STEP 1: transpose
        transpose::transpose(buffer, scratch, self.width, self.height);

        // STEP 2: perform FFTs of size `height`
        let height_scratch = if inner_scratch.len() > buffer.len() {
            &mut inner_scratch[..]
        } else {
            &mut buffer[..]
        };
        self.height_size_fft
            .process_with_scratch(scratch, height_scratch)?;

        // STEP 3: Apply twiddle factors
        self.apply_twiddles(scratch);

        // STEP 4: transpose again
        transpose::transpose(scratch, buffer, self.height, self.width);

        // STEP 5: perform FFTs of size `width`
        self.width_size_fft
            .process_outofplace_with_scratch(buffer, scratch, inner_scratch)?;

        // STEP 6: transpose again
        transpose::transpose(scratch, buffer, self.width, self.height);
        Ok(())
    }

    fn perform_fft_immut(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch_raw: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // STEP 1: transpose
        transpose::transpose(input, output, self.width, self.height);

        // STEP 2: perform FFTs of size `height`
        self.height_size_fft
            .process_with_scratch(output, scratch_raw)?;

        // STEP 3: Apply twiddle factors
        self.apply_twiddles(output);

        let (scratch, inner_scratch) = scratch_raw.split_at_mut(self.len());

        // STEP 4: transpose again
        transpose::transpose(output, scratch, self.height, self.width);

        // STEP 5: perform FFTs of size `width`
        self.width_size_fft
            .process_with_scratch(scratch, inner_scratch)?;

        // STEP 6: transpose again
        transpose::transpose(scratch, output, self.width, self.height);
        Ok(())
    }

    fn perform_fft_out_of_place(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // SIX STEP FFT:

        // STEP 1: transpose
        transpose::transpose(input, output, self.width, self.height);

        // STEP 2: perform FFTs of size `height`
        let height_scratch = if scratch.len() > input.len() {
            &mut scratch[..]
        } else {
            &mut input[..]
        };
        self.height_size_fft
            .process_with_scratch(output, height_scratch)?;

        // STEP 3: Apply twiddle factors
        self.apply_twiddles(output);

        // STEP 4: transpose again
        transpose::transpose(output, input, self.height, self.width);

        // STEP 5: perform FFTs of size `width`
        let width_scratch = if scratch.len() > output.len() {
            &mut scratch[..]
        } else {
            &mut output[..]
        };
        self.width_size_fft
            .process_with_scratch(input, width_scratch)?;

        // STEP 6: transpose again
        transpose::transpose(input, output, self.width, self.height);
        Ok(())
    }
}
boilerplate_fft!(
    MixedRadix,
    |this: &MixedRadix<_>| this.twiddles.len(),
    |this: &MixedRadix<_>| this.scratch.inplace,
    |this: &MixedRadix<_>| this.scratch.outofplace,
    |this: &MixedRadix<_>| this.scratch.immutable
);

/// Implementation of the Mixed-Radix FFT algorithm, specialized for smaller input sizes
///
/// This algorithm factors a size n FFT into n1 * n2, computes several inner FFTs of size n1 and n2, then combines the
/// results to get the final answer
///
/// ~~~
/// // Computes a forward FFT of size 40 using MixedRadixSmall
/// use std::sync::Arc;
/// use wavegraph_fft::algorithm::MixedRadixSmall;
/// use wavegraph_fft::algorithm::butterflies::{Butterfly5, Butterfly8};
/// use wavegraph_fft::{Fft, FftDirection};
/// use wavegraph_fft::num_complex::Complex;
///
/// let len = 40;
///
/// let mut buffer = vec![Complex{ re: 0.0f32, im: 0.0f32 }; len];
///
/// // we need to find an n1 and n2 such that n1 * n2 == 40
/// // n1 = 5 and n2 = 8 satisfies this
/// let inner_fft_n1 = Arc::new(Butterfly5::new(FftDirection::Forward));
/// let inner_fft_n2 = Arc::new(Butterfly8::new(FftDirection::Forward));
///
/// // the mixed radix FFT length will be inner_fft_n1.len() * inner_fft_n2.len() = 40
/// let fft = MixedRadixSmall::new(inner_fft_n1, inner_fft_n2).expect("valid plan");
/// fft.process(&mut buffer).expect("valid transform dimensions");
/// ~~~
pub struct MixedRadixSmall<T> {
    twiddles: Box<[Complex<T>]>,

    width_size_fft: Arc<dyn Fft<T> + Send + Sync>,
    width: usize,

    height_size_fft: Arc<dyn Fft<T> + Send + Sync>,
    height: usize,

    direction: FftDirection,
}

impl<T: FftNum> MixedRadixSmall<T> {
    /// Combines two transforms into an FFT of length `width_fft.len() * height_fft.len()`.
    ///
    /// # Errors
    ///
    /// Returns an error if the directions differ, either length is zero,
    /// or a required table length overflows.
    /// Each inner FFT must also use no out-of-place scratch and at most
    /// its own length in scratch elements for in-place transforms.
    pub fn new(
        width_fft: Arc<dyn Fft<T> + Send + Sync>,
        height_fft: Arc<dyn Fft<T> + Send + Sync>,
    ) -> Result<Self, crate::TransformError> {
        if width_fft.fft_direction() != height_fft.fft_direction() {
            return Err(crate::TransformError::InvalidDirection);
        }

        let width = width_fft.len();
        let height = height_fft.len();
        if width == 0 || height == 0 {
            return Err(crate::TransformError::InvalidLength);
        }
        let len = width
            .checked_mul(height)
            .ok_or(crate::TransformError::SizeOverflow)?;
        crate::plan::check_len::<T>(len)?;

        for plan in [&width_fft, &height_fft] {
            if plan.get_outofplace_scratch_len() != 0 || plan.get_inplace_scratch_len() > plan.len()
            {
                return Err(crate::TransformError::InsufficientScratch);
            }
        }

        let direction = width_fft.fft_direction();

        let twiddles = make_twiddles(len, height, direction);

        Ok(Self {
            twiddles,

            width_size_fft: width_fft,
            width,

            height_size_fft: height_fft,
            height,

            direction,
        })
    }

    fn perform_fft_inplace(
        &self,
        buffer: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // SIX STEP FFT:
        // STEP 1: transpose
        unsafe { array_utils::transpose_small(self.width, self.height, buffer, scratch) };

        // STEP 2: perform FFTs of size `height`
        self.height_size_fft.process_with_scratch(scratch, buffer)?;

        // STEP 3 & 4: Apply twiddle factors and transpose
        unsafe {
            array_utils::transpose_small_twiddle(
                self.height,
                self.width,
                scratch,
                buffer,
                &self.twiddles,
            )
        };

        // STEP 5: perform FFTs of size `width`
        self.width_size_fft
            .process_outofplace_with_scratch(buffer, scratch, &mut [])?;

        // STEP 6: transpose again
        unsafe { array_utils::transpose_small(self.width, self.height, scratch, buffer) };
        Ok(())
    }

    fn perform_fft_immut(
        &self,
        input: &[Complex<T>],
        output: &mut [Complex<T>],
        scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // SIX STEP FFT:
        // STEP 1: transpose
        unsafe { array_utils::transpose_small(self.width, self.height, input, output) };

        // STEP 2: perform FFTs of size `height`
        self.height_size_fft.process_with_scratch(output, scratch)?;

        // STEP 3 & 4: Apply twiddle factors and transpose
        unsafe {
            array_utils::transpose_small_twiddle(
                self.height,
                self.width,
                output,
                scratch,
                &self.twiddles,
            )
        };

        // STEP 5: perform FFTs of size `width`
        self.width_size_fft.process_with_scratch(scratch, output)?;

        // STEP 6: transpose again
        unsafe { array_utils::transpose_small(self.width, self.height, scratch, output) };
        Ok(())
    }

    fn perform_fft_out_of_place(
        &self,
        input: &mut [Complex<T>],
        output: &mut [Complex<T>],
        _scratch: &mut [Complex<T>],
    ) -> Result<(), crate::TransformError> {
        // SIX STEP FFT:
        // STEP 1: transpose
        unsafe { array_utils::transpose_small(self.width, self.height, input, output) };

        // STEP 2: perform FFTs of size `height`
        self.height_size_fft.process_with_scratch(output, input)?;

        // STEP 3 & 4: Apply twiddle factors and transpose
        unsafe {
            array_utils::transpose_small_twiddle(
                self.height,
                self.width,
                output,
                input,
                &self.twiddles,
            )
        };

        // STEP 5: perform FFTs of size `width`
        self.width_size_fft.process_with_scratch(input, output)?;

        // STEP 6: transpose again
        unsafe { array_utils::transpose_small(self.width, self.height, input, output) };
        Ok(())
    }
}
boilerplate_fft!(
    MixedRadixSmall,
    |this: &MixedRadixSmall<_>| this.twiddles.len(),
    |this: &MixedRadixSmall<_>| this.len(),
    |_| 0,
    |this: &MixedRadixSmall<_>| this.len()
);

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::test_utils::check_fft_algorithm;
    use crate::{algorithm::Dft, test_utils::BigScratchAlgorithm};
    use alloc::sync::Arc;
    use alloc::vec::Vec;
    use num_traits::Zero;

    #[test]
    fn test_mixed_radix() {
        for width in 1..7 {
            for height in 1..7 {
                test_mixed_radix_with_lengths(width, height, FftDirection::Forward);
                test_mixed_radix_with_lengths(width, height, FftDirection::Inverse);
            }
        }
    }

    #[test]
    fn test_mixed_radix_small() {
        for width in 2..7 {
            for height in 2..7 {
                test_mixed_radix_small_with_lengths(width, height, FftDirection::Forward);
                test_mixed_radix_small_with_lengths(width, height, FftDirection::Inverse);
            }
        }
    }

    fn test_mixed_radix_with_lengths(width: usize, height: usize, direction: FftDirection) {
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(width, direction).expect("valid transform"));
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(height, direction).expect("valid transform"));

        let fft = MixedRadix::new(width_fft, height_fft).expect("valid transform");

        check_fft_algorithm(
            &fft,
            width.checked_mul(height).expect("small test FFT"),
            direction,
        );
    }

    fn test_mixed_radix_small_with_lengths(width: usize, height: usize, direction: FftDirection) {
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(width, direction).expect("valid transform"));
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> =
            Arc::new(Dft::new(height, direction).expect("valid transform"));

        let fft = MixedRadixSmall::new(width_fft, height_fft).expect("valid transform");

        check_fft_algorithm(
            &fft,
            width.checked_mul(height).expect("small test FFT"),
            direction,
        );
    }

    #[test]
    fn test_mixed_radix_small_rejects_inner_len_product_overflow() {
        // Regression test for a memory safety issue: MixedRadixSmall accepts safe
        // user-provided Fft trait objects, so adversarial `len()` values must be
        // rejected before a wrapped length can validate a tiny buffer and then
        // reach unsafe transpose_small with the original huge dimensions.
        let width_fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(BigScratchAlgorithm {
            len: usize::MAX,
            inplace_scratch: 0,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        });
        let height_fft: Arc<dyn Fft<f32> + Send + Sync> = Arc::new(BigScratchAlgorithm {
            len: usize::MAX,
            inplace_scratch: 0,
            outofplace_scratch: 0,
            immut_scratch: 0,
            direction: FftDirection::Forward,
        });

        assert!(matches!(
            MixedRadixSmall::new(width_fft, height_fft),
            Err(crate::TransformError::SizeOverflow)
        ));
    }

    // Verify that the mixed radix algorithm correctly provides scratch space to inner FFTs
    #[test]
    fn test_mixed_radix_inner_scratch() {
        let scratch_lengths = [1, 5, 25];

        let mut inner_ffts: Vec<Arc<dyn Fft<f32> + Send + Sync>> = Vec::new();

        for &len in &scratch_lengths {
            for &inplace_scratch in &scratch_lengths {
                for &outofplace_scratch in &scratch_lengths {
                    for &immut_scratch in &scratch_lengths {
                        inner_ffts.push(Arc::new(BigScratchAlgorithm {
                            len,
                            inplace_scratch,
                            outofplace_scratch,
                            immut_scratch,
                            direction: FftDirection::Forward,
                        }));
                    }
                }
            }
        }

        for width_fft in inner_ffts.iter() {
            for height_fft in inner_ffts.iter() {
                let fft = MixedRadix::new(Arc::clone(width_fft), Arc::clone(height_fft))
                    .expect("valid transform");

                let mut inplace_buffer = vec![Complex::zero(); fft.len()];
                let mut inplace_scratch = vec![Complex::zero(); fft.get_inplace_scratch_len()];

                fft.process_with_scratch(&mut inplace_buffer, &mut inplace_scratch)
                    .expect("valid transform dimensions");

                let mut outofplace_input = vec![Complex::zero(); fft.len()];
                let mut outofplace_output = vec![Complex::zero(); fft.len()];
                let mut outofplace_scratch =
                    vec![Complex::zero(); fft.get_outofplace_scratch_len()];
                fft.process_outofplace_with_scratch(
                    &mut outofplace_input,
                    &mut outofplace_output,
                    &mut outofplace_scratch,
                )
                .expect("valid transform");

                let immut_input = vec![Complex::zero(); fft.len()];
                let mut immut_output = vec![Complex::zero(); fft.len()];
                let mut immut_scratch = vec![Complex::zero(); fft.get_immutable_scratch_len()];

                fft.process_immutable_with_scratch(
                    &immut_input,
                    &mut immut_output,
                    &mut immut_scratch,
                )
                .expect("valid transform");
            }
        }
    }
}
